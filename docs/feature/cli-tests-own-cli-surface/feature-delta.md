<!-- markdownlint-disable MD024 -->
# cli-tests-own-cli-surface: feature delta

Wave: DISCUSS (2026-12-28). Brownfield, infrastructure (test tooling and test placement). No operator-visible behaviour changes. Origin: GH #428 (cross-reference only).

## Wave: DISCUSS / [REF] Persona ID

`marcus-platform-verification-engineer` (`docs/product/personas/marcus-platform-verification-engineer.yaml`), with the implementing agents (crafter, acceptance designer) who copy whatever precedent the tree shows. No persona change.

## Wave: DISCUSS / [REF] JTBD one-liner

When Marcus, or an agent working for him, adds or changes a test for server or system behaviour, he wants every test to sit with the behaviour it proves, so a failure names the owner that broke and no agent copies "boot the server from a CLI test" as a precedent. Job: `job_id: infrastructure-only` (user ruling, Decision 4). `infrastructure_rationale`: the work changes where tests live and how they are driven, changes no operator-visible behaviour, and serves the existing verification jobs (J-PLAT-001, J-PLAT-007) only indirectly. `docs/product/jobs.yaml` and the journeys are not updated: an infrastructure-only feature adds no job, and `declare-where-a-metal-test-runs.yaml` step 1 already states the rule moved tests must follow (placement declared on the test, in the same commit).

## Wave: DISCUSS / [REF] Locked decisions

| ID | Decision | Date | Status |
|---|---|---|---|
| D1 | Feature type: infrastructure (test tooling and test placement). No operator-visible behaviour change. | 2026-12-28 | User ruling |
| D2 | No walking skeleton; brownfield. | 2026-12-28 | User ruling |
| D3 | UX depth: lightweight. | 2026-12-28 | User ruling |
| D4 | JTBD: `infrastructure-only` escape valve on every story; lean density, Tier-1 [REF] sections only. | 2026-12-28 | User ruling |
| D5 | Each of the 36 files is moved to the crate that owns the behaviour (or `tests/conformance` when the contract spans owners), or, when it checks the CLI's own surface, rewritten against a scripted control plane and kept. A mixed test is split, never moved whole. | 2026-12-28 | Issue contract |
| D6 | Done when no test under `crates/overdrive-cli/tests/` starts the server and `CLI_SERVER_BOOT_ALLOWLIST` is empty. | 2026-12-28 | Issue contract |

No PROPOSED decisions are added. Every open choice is an OPEN QUESTION below.

## Wave: DISCUSS / [REF] Grounding (production premise)

Traced in the tree, not designed here (`.claude/rules/development.md` § "Ground the premise").
- The state this feature removes is real and mechanically enumerated: `CLI_SERVER_BOOT_ALLOWLIST` (`xtask/src/placement_lint.rs:170-210`) holds 36 entries, identical to the 36 files in the issue (the code comment at `:192` still says 16 of them are "not in GH #428's list": stale, the issue list was extended). `placement-lint` reports `cli-test-starts-server` for any new one.
- Detection is token-based (`starts_server`, `:211-236`): `run_server`, `run_with_adapters`, `serve::run`, `ServerConfig` beside `overdrive_control_plane`, or a helper module (stem ending `_support` / `_fixture`) that does. It does not follow a call into a sibling module with another name (see OQ-6: `guest_activation_bound.rs`).
- `overdrive-cli`'s tests already hold the destination shape for the CLI half: `route_withdraw_error_mapping.rs` and `workload_delete_stream_end.rs` script the control plane inline (mint CA, rustls config, one axum route, `write_trust_triple`). No shared helper exists; the recipe is copy-pasted (also twice inside `acceptance/service_kind_vm_workloads.rs`).
- `tests/conformance` already hosts guest-placed tests (`#[overdrive_test(guest = "cgroup-default"[, profile = "nested-launch-rustc"])]`, e.g. `vm_lifecycle_completion.rs:54`), has no `kvm-tests` feature and no `overdrive-cli` dependency, and drives the exported handler. Its harness offers `DirectHandlerHarness` (Sim ports, restart over a retained data dir), `PublicApi` (`get`, `delete`, `post_json`, `submit_workload`, `one_replica_running`, `stop_workload`), `VmLifecycleWorld` (real composition, real guests), `RouteNode`. It lacks: a kill-and-reboot of the server, a `describe`/restart/node surface on `PublicApi`, an HTTP/1 upgrade client for the tunnel, a `RemotePeer`/capture-guard world like `vsock_support::Lane`.
- `crates/overdrive-cli/CLAUDE.md` § "Endpoint resolution" → "Tests" already describes the scripted control plane (the issue text says it tells tests to start a server; that is out of date). What still describes a transition is § "Test scope" (the "legacy being moved out under #428" sentence) and `.claude/rules/testing.md:53` and `:2133`.
- Precedent for a move: `refuse-delete-of-a-routed-service` authored its end-to-end tests directly in `tests/conformance` (four test files, `src/route_reference.rs` harness, two `PublicApi` additions) and kept scripted CLI tests. It recorded no before/after test accounting; this feature must (K2).

## Wave: DISCUSS / [REF] Inventory of the 36 files

Paths are under `crates/overdrive-cli/tests/`. "Test fns" are counts reported by reading the files; DISTILL pins the baseline with `nextest list`. Destinations are **candidates**; DESIGN pins them. Placement: `G` = `#[overdrive_test(guest="cgroup-default")]`, `G/n` = profile `nested`, `G/nl` = `nested-launch`, `G/nlr` = `nested-launch-rustc`, `kvm` = file cfg `kvm-tests`, `HP` = host_pure, `n/r` = not recorded by the sweep (DESIGN reads it). Destination codes: CONF = `tests/conformance`; CP/HOST/WORKER = that crate's integration suite; CLI-S = stays in the CLI, rewritten against a scripted control plane (host_pure, no guest).

| # | File | Proves (one line) | Owners spanned | Test fns | Class | Candidate destination | Placement | Fixture |
|---|---|---|---|---|---|---|---|---|
| 1 | acceptance/service_kind_vm_workloads.rs | Service deploy forwards the VM driver; streamed stable ordering | CLI, control plane intent | 3 | MIXED | S-SVM-23 persisted-driver half to CP; S-SVM-24/25 already scripted, stay (CLI-S) | module HP; S-SVM-23 G | inlined `spawn_server` |
| 2 | integration/cluster_and_node_commands.rs | `cluster status` / `node list` handlers; Transport error | CLI, control plane, reconciler runtime, node health | 3 | MIXED | message, shape, Transport to CLI-S; registry, broker, node-row to CP | G | serve_fixture (Sim) |
| 3 | integration/deploy.rs | `deploy` handler outputs and errors | CLI, control plane submit | 6 | MIXED | 4 tests (invalid spec, malformed TOML, unreachable endpoint, no raw reqwest token) CLI-S; `Inserted`/digest and `[job]` halves to CP | G | serve_fixture (Sim) |
| 4 | integration/deploy_udp_walking_skeleton.rs | UDP Service accepted; persisted intent carries `Proto::Udp` | CLI render, control plane, redb | 1 | MIXED | "Accepted." render to CLI-S; persisted-intent half to CP | G | serve_fixture (Sim) |
| 5 | integration/endpoint_from_config.rs | `deploy` with only `config_path` reaches the endpoint the config names | CLI, `ApiClient::from_config` | 1 | CLI-S (+ server half duplicated) | CLI-S | G | serve_fixture |
| 6 | integration/http_client.rs | `ApiClient` trust, transport and status mapping | CLI, control plane | 7 | MIXED | Transport, ConfigLoad, 400 mapping, TLS-mismatch to CLI-S; node_list and round-trip server halves to CP or duplicates (OQ-4) | G | own `run_server` boot |
| 7 | integration/operator_tunnel_refusals.rs | Four tunnel refusals with empty stdout | control plane tunnel route, intent | 4 | MIXED (light) | CP (or CONF); CLI half already in `acceptance/tunnel_cli_surface.rs` | G | serve_fixture (Sim) |
| 8 | integration/public_ingress_gateway.rs | Route deploy/withdraw/status through the operator client | CLI, control plane, gateway, observation | 8 | MIXED | rendered three lines, InvalidSpec, one-shot modes to CLI-S; declare/replace/conflict, status 500 recovery, status body to CONF | G | serve_fixture, `issue_fault_store` |
| 9 | integration/serve_fixture.rs | FIXTURE: boots `run_with_adapters` with Sim KEK/dataplane/VM ports | CLI serve, control plane | 0 | fixture, 25 importers | deleted with its last importer | n/a | n/a |
| 10 | integration/serve_probe_refusal.rs | `serve` refuses to start when the cgroup probe fails | CLI serve entry, host cgroup probe | 1 | CLI-S or CP (OQ-7) | CLI-S for `CliError::ProbeRefused` mapping; probe refusal event to CP | n/r | `serve_args` only |
| 11 | integration/service_submit_streaming_cli_dispatch.rs | Streaming Service submit routes to the Service event consumer | CLI | 1 | CLI-S (assertion largely vacuous today) | CLI-S, scripted NDJSON stream | G, linux, serial | serve_fixture |
| 12 | integration/submit_jq_pipeline.rs | Piped submit emits a 64-char spec digest on the JSON lane | CLI | 1 | CLI-S | CLI-S with a fixed scripted digest | n/r | serve_fixture |
| 13 | integration/vm_reclamation_tier3.rs | Reclamation sweeps surviving VMMs, scopes, rootfs clones | reconciler, worker VmDriver, host cgroup/VMM, SVID | 11 | SYSTEM | CONF or CP/HOST kvm lane (OQ-3) | G/nlr, kvm, serial | serve_fixture, VmFixture |
| 14 | integration/vm_stop_restart_and_vmm_death.rs | VM exit/stop classification, confinement, guest-control teardown | worker, host launcher (Landlock), control plane | 14 | MIXED (1 render test) | cross-owner terminals to CONF; Landlock/guest-control to HOST/WORKER; `confinement_adds_no_new_operator_surface` to CLI render test | G/nlr, kvm, serial | serve_fixture, VmFixture, in-file Vmm double |
| 15 | integration/vm_walking_skeleton.rs | VM journey: exit codes, containment, seccomp filter, OOM, boot refusals | control plane, worker, host launcher, vsock | 14 | SYSTEM (also a helper exporter) | journey to CONF; seccomp filter, reflink refusal to HOST/WORKER | G/nlr, kvm, serial | serve_fixture, VmFixture, vsock_support |
| 16 | integration/volume_boot_probe.rs | Boot refusal on a broken volume pool; healthy and unlabelled node | control plane boot, host `VolumePoolProbe` | 4 | SYSTEM | CP (Sim-based) | 3 G, 1 G/nl+kvm | serve_fixture |
| 17 | integration/vsock_fault_matrix.rs | Five vsock fault outcomes (serve death, guest reset, VMM kill, stalled reader, UDP slot release) | CLI serve/deploy, control plane, worker, host forwarder, kernel | 5 | SYSTEM | CONF (needs kill/reboot primitive) | G/n, kvm, serial | vsock_support Lane |
| 18 | integration/vsock_support.rs | FIXTURE: `Lane` (serve + guest kit + RemotePeer + capture guards) | CLI handlers, serve, guest kit | 0 | fixture, 11 importers | replaced in CONF; deleted with last importer | n/a | serve_fixture, serve_lifetime_support |
| 19 | integration/walking_skeleton.rs | Deploy/describe wire shape, idempotency, 409, cluster status, config persists | CLI, control plane | 3 | MIXED | digest/idempotency/409/cluster status to CP or CONF; output mapping to CLI-S | G | serve_fixture (Sim) |
| 20 | integration/workload_restart.rs | `workload restart` outcomes Restarted / Resumed / 404 | CLI, control plane sentinel | 3 | MIXED | sentinel semantics to CP (`restart_generation_invariant.rs` exists); label preservation and exit code to CLI-S | G | serve_fixture (Sim) |
| 21 | integration/guest_public_dns.rs | Guest `getaddrinfo` through the node responder and upstream | control plane DNS, guest, host resolver | 4 | SYSTEM | CONF | G/n, kvm | Lane, ScriptedDnsUpstream |
| 22 | integration/guest_stack_mtls_egress.rs | Guest-stack transparent mTLS egress and describe; packet-oracle tests | CLI, control plane, worker, host, store-local, netns/capture | 9 | MIXED | non-mesh passthrough, cleanup, exit-78 to CONF; describe render to CLI render test; 5 synthetic packet-decoder tests to `overdrive-testing`/HOST (no guest needed) | 4 G/nlr+kvm, 5 G | serve_fixture(`serve_with_vm`), VmFixture, NetNs |
| 23 | integration/nested_virtualization_guest.rs | Opted-in guest gets `/dev/kvm`, plain guest does not | control plane, worker, guest | 2 | SYSTEM | CONF | G/n | Lane |
| 24 | integration/nested_virtualization_restart.rs | Restart that withdraws the nested declaration stops launches | control plane, Sim VMM | 1 | MIXED (render line) | CP; `describe` text to CLI render test | G/nl | serve_fixture; exports `boot`, `deploy_job`, `recording_vmm`, `vm_job` to `guest_activation_bound.rs` |
| 25 | integration/node_configuration.rs | Node file id, region, vsock ports, boot refusals | control plane boot, node-file loader | 8 | SYSTEM | CP, if the node-file loader is control-plane owned (OQ-7) | G | serve_fixture, `serve_with_vm` |
| 26 | integration/operator_tunnel_routing.rs | Instance selection and six refusal classes on real guests | control plane tunnel, restart, guest | 6 | MIXED (1 test) | CONF; split `the_six_failure_classes_print_six_distinct_messages` | G/n, kvm, serial | tunnel support, Lane |
| 27 | integration/operator_tunnel_session.rs | Byte-exact bidirectional transfer, half-close, backpressure, vanish | tunnel conductor, guest-flow owner, host dataplane | 7 | SYSTEM | CONF (needs an HTTP/1 upgrade client) | G/n, kvm, serial | tunnel support, Lane |
| 28 | integration/operator_tunnel_support.rs | FIXTURE: `TunnelRun` stdio harness over `commands::tunnel::tunnel`, `/proc/net/tcp` observers | CLI tunnel handler | 0 | fixture, 3 importers | rebuilt in CONF over a raw upgrade client | n/a | Lane, serve_fixture |
| 29 | integration/operator_tunnel_teardown.rs | How an open tunnel ends per cause; nothing left behind | server shutdown, supervisor, VMM kill, vhost-vsock | 6 | MIXED (1 test) | CONF; `ConnectionLost` mapping to CLI-S | G/n, kvm, serial | tunnel support, Lane |
| 30 | integration/serve_lifetime_fail_stop.rs | Interrupt vs shared-network fail-stop precedence, 10 s bound, exit 0/1 | CLI `ServeLifetime`, control-plane supervisor, netlink | 4 | MIXED in kind | CONF for supervisor/nft; CLI-owned precedence and exit mapping needs a scripted handle (OQ-7) | G, kvm, serial | serve_fixture, serve_lifetime_support |
| 31 | integration/vm_boot_failure_vocabulary.rs | Boot-failure cause named precisely; failed launches leak nothing | worker, host, control plane, CLI render | 10 + 1 RED | MIXED (17 render uses) | typed reason and leak checks to CONF/WORKER; wording to pure `render::workload_describe` tests | kvm; RED is G + `should_panic` | serve_fixture, VmFixture |
| 32 | integration/vm_crash_mid_launch.rs | Serve crash after VMM spawn leaves nothing outside a swept scope | host `CloudHypervisorVmm`, reclamation | 1 | SYSTEM | HOST (next to `vmm_launch_in_scope.rs`) | n/r | serve_fixture, `serve_lifetime_support`, `fixtures/standin_hypervisor.rs` |
| 33 | integration/vm_resources_sizing.rs | Declared cpu/memory become guest-observed vCPUs and memory | worker, host, guest | 4 | MIXED (1 render line) | WORKER or CONF; `Memory:` line to CLI render test | n/r | serve_fixture, VmFixture |
| 34 | integration/volume_survives.rs | Volume data survives restart, VMM kill, stop; claim, flush | volume pool, host dm, VMM, reconcilers | 9 | SYSTEM (1 render call) | HOST/CP kvm lane or a CONF volume file | profile `volume-pool` | serve_fixture, vsock_cid, serve_lifetime_support |
| 35 | integration/vsock_density.rs | 64 VMs each round-trip through their own attachment; serve-down fail-closed | as 17 plus nft/routes | 2 | SYSTEM + BENCHMARK-SHAPED | small fixed case to CONF; the 64-VM cohort is a user decision (OQ-5) | G/nested-cohort, kvm | Lane |
| 36 | integration/vsock_walking_skeleton.rs | One VM round-trips TCP/UDP; VIP dial, mTLS, probes, ephemeral population, stop delta | as 17 | 1 (~250 lines) | SYSTEM | CONF | G/n, kvm | Lane, `guest_stack_mtls_egress::assert_exact_operator_stopped_service_lifecycle_delta` |

### Inventory summary

- Files by candidate disposition: 3 fixtures (9, 18, 28); 4 stay as CLI-S rewrites (5, 10, 11, 12); 14 mixed or split (1, 2, 3, 4, 6, 8, 14, 19, 20, 22, 24, 31, 33, 35); 8 whole moves to `tests/conformance` (17, 21, 23, 26, 27, 29, 30, 36); 5 whole moves to an owning crate (7, 16, 25, 32, 34); 2 VM-lifecycle moves whose home DESIGN pins (13, 15).
- 13 files mix CLI-surface and system assertions and are split, never moved whole (1, 2, 3, 4, 6, 8, 14, 19, 20, 22, 24, 31, 33); #30 is mixed in kind (CLI-owned lifetime logic proven through a real supervisor).
- Roughly 165 test fns in total (sum of the sweep counts; DISTILL pins the exact baseline). About 25 test fns have a CLI-surface half; the rest are system.
- Benchmark-shaped: **one**, `vsock_density.rs` (`ATTACHMENTS = 64`, 600 s bounds: a cohort, no percentile). Borderline, kept as single deterministic cases but to confirm at DESIGN: `vsock_fault_matrix.rs` (1,100 UDP sockets to exercise slot release), `operator_tunnel_session.rs` (16 MiB each way), `operator_tunnel_teardown.rs` (1 GiB stream never fully read). `guest_public_dns.rs` asserts one `PROMPT_MS = 1000` ceiling per lookup, not a distribution. No file asserts a percentile.
- Not one file spawns the `overdrive` binary.

### Importer graph (it fixes the slice order)

- `serve_fixture` (25 importers, every other file on the list that boots) leaves last. `vsock_support::Lane` (11 importers: 21, 23, 26-29, 15, 34, 35, 36, 17) and `operator_tunnel_support` (3) follow their importers.
- `vm_walking_skeleton` exports `TeardownBound`, `write_toml`, `build_spin_binary`, `stage_rootfs_with_extra_binary`, `vm_job_toml` that tunnel, vsock and egress files import. `guest_stack_mtls_egress` exports `assert_exact_operator_stopped_service_lifecycle_delta` that `vsock_walking_skeleton` imports. These helpers must be promoted before their importers can leave one at a time (OQ-3).
- `serve_lifetime_support.rs` is not on the list or the allowlist (it takes an already-booted handle); importers are 30, 32, 34 and `vsock_support`. It becomes dead when they leave and is deleted with the last.
- `fixtures/standin_hypervisor.rs`: importer 32 only.
- Outside the list: `guest_activation_bound.rs` reaches the server by importing `nested_virtualization_restart::{boot, deploy_job, recording_vmm, vm_job}`; the lint does not see it (OQ-6).

## Wave: DISCUSS / [REF] Scope assessment (Elephant Carpaccio gate)

Result: **OVERSIZED, split into slices inside one feature** (the done condition and the shared fixtures are single; user confirmation requested, OQ-1). Signals hit: 36 files, about 165 tests (>10 stories-worth), 6 bounded contexts touched (CLI, `tests/conformance`, control plane, host, worker, `overdrive-testing`), more than 5 integration points for the harness (kill/reboot serve, public-API describe, RemotePeer/capture guards, HTTP/1 upgrade client, scripted control plane).

Ten slices, each leaving the suite green and shrinking `CLI_SERVER_BOOT_ALLOWLIST` (slice 10 is the one exception: it deletes the empty list). Briefs in `slices/`. Allowlist after each slice: 36 → 34 → 26 → 20 → 19 → 17 → 15 → 12 → 7 → 0.

| Slice | Files | Allowlist | Riskiest assumption it tests | Approx tests |
|---|---|---|---|---|
| 01 conformance real-guest lane | 21, 23 | 36→34 | `tests/conformance` can host `Lane`-shaped real-guest tests through the public API | 6 |
| 02 scripted control plane, CLI surface | 1, 2, 3, 4, 5, 6, 11, 12 | 34→26 | One scripted control plane covers JSON 200/400/404/409, NDJSON streams and a TLS-mismatch CA | 23 |
| 03 server contracts without a guest | 10, 16, 19, 20, 24, 25 | 26→20 | Node-file, probe and volume-pool refusals are reachable without the CLI's `serve` args | ~20 |
| 04 gateway Route surface | 8 | 20→19 | Route status/declare system halves have a non-duplicating home | 8 |
| 05 VM run and stop | 14, 15 | 19→17 | Shared VM helpers can be promoted without a flag day | 28 |
| 06 VM reclaim and crash | 13, 32 | 17→15 | Reclamation tests drive the production owner from conformance/host | 12 |
| 07 VM boot, sizing, volumes | 31, 33, 34 | 15→12 | Render wording is testable as pure render tests with no server | 24 |
| 08 vsock and guest stack | 17, 22, 30, 35, 36 | 12→7 | Kill/reboot serve and the cohort split work in conformance | 21 |
| 09 operator tunnel and fixture retirement | 7, 26, 27, 29 + 18, 28, 9 | 7→0 | A raw HTTP/1 upgrade client can carry the tunnel wire in conformance | 23 |
| 10 close-out | none | 0→0 | n/a | n/a |

Sizes: slices 02, 03 and 05 are over the 3-day limit (slice 09 shrank when file 7 left) and may be cut at the by-file cut lines; the cut line is by file, never by half a file. Order is learning leverage first, bounded by the importer graph (slice 09 comes last because it needs the promoted helpers and the `Lane` equivalent from 01 and 05).

## Wave: DISCUSS / [REF] System constraints (apply to every story)

- SC1 Each moved test keeps its name and its exact assertions, or, when split, each assertion appears in exactly one destination test, or is dropped under an approved ruling (a covering test named in the OQ-4 drop list, or a tautology or non-production-state ruling: D4, D28, D29); test selection (`-E 'test(...)'` filters and `#[overdrive_test]` placement) is preserved.
- SC2 A conformance or owner-crate test drives the exported server handler through its public API in-process; it never calls `overdrive_cli::commands::*`, never spawns the `overdrive` binary (`tests/conformance/CLAUDE.md`).
- SC3 Every moved or new test carries its placement declaration in the same commit; `cargo xtask placement-lint` is clean.
- SC4 `.claude/rules/domain-naming.md` holds: no roadmap step IDs in file names, headings, identifiers or log messages of anything this feature adds.
- SC5 No test lane, xtask subcommand, fixture crate or benchmark family is added without user approval (OQ-2, OQ-3, OQ-5 hold the proposals).
- SC6 Real-guest tests count as delivered only when they ran on an ordinary native Metal run (`substrate=native`); a Lima or virtualized result is iteration signal only.

## Wave: DISCUSS / [REF] User stories

All stories are `@infrastructure` (D4): `job_id: infrastructure-only`, no Elevator Pitch. Each carries the same `infrastructure_rationale`: it relocates tests and changes how they are driven; no operator-visible behaviour changes.

### US-CTO-1: Real-guest tests run from conformance

`job_id: infrastructure-only`

**Problem.** Marcus finds `guest_public_dns.rs` and `nested_virtualization_guest.rs` in `overdrive-cli`, so a DNS or nested-KVM failure on a node pages the CLI owner, and the next agent copies the `Lane` pattern into a new CLI test.

**Solution.** The six tests (4 + 2) run from `tests/conformance` through the public API on the `nested` profile.

**Domain examples.**
1. `a_vm_guest_resolves_a_public_name_through_its_default_resolver_and_connects` passes in `overdrive-system-conformance` on a native Metal run.
2. `an_opted_in_guest_creates_a_vm_and_a_plain_guest_on_the_same_node_cannot` passes with the same assertions and the `nested` profile.
3. `with_the_upstream_unreachable_the_guest_lookup_ends_with_a_definite_error` keeps its 1,000 ms promptness ceiling.

**UAT scenarios.**
- A moved DNS test keeps its assertions. Given `guest_public_dns.rs` is gone from `overdrive-cli`, When Marcus runs the conformance package on Metal, Then the four DNS tests pass under their original names.
- Both nested-virtualization outcomes still hold. Given the plain guest and the opted-in guest, Then only the opted-in one creates a VM.
- The CLI crate no longer boots a guest for them. Given `placement-lint`, Then neither file is on the allowlist and no finding names them.
- The conformance tests never call the CLI. Given the moved tests, Then none imports `overdrive_cli`.

**Acceptance criteria.**
- [ ] AC1.1 The 7 tests exist in `tests/conformance` with their original names and assertions; the three source files (21, 23, 32) are deleted.
- [ ] AC1.2 Allowlist is 33 entries; `placement-lint` and `conformance-lint` are clean.
- [ ] AC1.3 Each test carries `#[overdrive_test(guest = "cgroup-default", profile = ...)]` with the profile the DESIGN destination table pins (`nested` for files 21 and 23, `nested-launch-rustc` for file 32) and runs green on an ordinary native Metal run.
- [ ] AC1.4 `tests/conformance/Cargo.toml` has no `overdrive-cli` dependency.

**Outcome KPI.** Who: agents adding a real-guest test. Does what: find one conformance precedent instead of a CLI precedent. By how much: allowlist 36 → 33 after this slice; conformance real-guest `Lane`-shaped precedents 0 → 3 files. Measured by: `placement-lint` listing and the conformance test list. Baseline: 0 conformance precedents of this shape (K1, K3 carry the feature-level targets).

### US-CTO-2: CLI-surface tests run against a scripted control plane

`job_id: infrastructure-only`

**Problem.** `deploy.rs`, `http_client.rs` and `endpoint_from_config.rs` boot a real server to prove argument parsing, rendering and error mapping. Four `deploy.rs` tests boot a server only to mint a trust triple and then point it at `127.0.0.1:1`. `service_submit_streaming_cli_dispatch.rs` tolerates almost any outcome, so it proves little.

**Solution.** Each CLI-surface assertion runs against a scripted control plane (host_pure, no guest); each system half goes to the owner or is shown to be covered.

**Domain examples.**
1. `submit_with_malformed_toml_syntax_returns_invalid_spec` (in `deploy.rs`) runs host_pure with no server.
2. `stringify_reqwest_error_reports_tls_handshake_distinctly_from_tcp_refused` runs against a scripted TLS server whose CA differs from the trust triple.
3. `job_submit_reads_endpoint_from_config_when_no_override_is_provided` asserts the scripted server was hit and `output.endpoint` equals the config's endpoint.
4. `cli_submit_streaming_service_routes_to_service_submit_event_consumer` now asserts the Service event consumer rendered a Stable summary from a scripted NDJSON stream.

**UAT scenarios.**
- Invalid, malformed and unreachable deploys render as before without a server.
- A 400 with `field=replicas` maps to `CliError::HttpStatus` with that field.
- A server presenting another CA is reported as a TLS handshake failure, not a refused connection.
- The `Inserted` outcome and the 64-char digest of a real submit are still asserted by a control-plane test.
- `workload describe`'s empty-state message and `cluster status` output shape render from scripted answers.

**Acceptance criteria.**
- [ ] AC2.1 The 8 files (#1-6, 11, 12) no longer start the server and are off the allowlist (33 → 25).
- [ ] AC2.2 Every CLI-surface assertion in them exists in a host_pure test whose scripted answer is stated in the test; no scripted test reads a field from a real server.
- [ ] AC2.3 Every system assertion removed from the CLI crate appears in a control-plane (or conformance) test, or is mapped to a named existing covering test approved under OQ-4.
- [ ] AC2.4 The scripted-control-plane recipe exists once (home per OQ-2) and the copies in `route_withdraw_error_mapping.rs`, `workload_delete_stream_end.rs` and `service_kind_vm_workloads.rs` use it.
- [ ] AC2.5 `service_submit_streaming_cli_dispatch.rs` asserts a stated outcome (no tolerated-error branch).

**Outcome KPI.** Who: CLI test suite runs. Does what: run in the default host lane with no server. By how much: CLI tests needing a booted server 8 files → 0 for these files; guest-placed CLI test fns drop by about 23. Measured by: placement declarations per file. Baseline: all 8 files `G`.

### US-CTO-3: Server contracts without a guest live with the server

`job_id: infrastructure-only`

**Problem.** `node_configuration.rs`, `walking_skeleton.rs`, `workload_restart.rs`, `volume_boot_probe.rs`, `nested_virtualization_restart.rs` and `serve_probe_refusal.rs` prove node-file loading, boot refusals, idempotent submit, restart sentinel semantics and volume-pool probing through the CLI, so a server regression is reported as a CLI failure.

**Solution.** Each server contract moves to the control plane (or conformance) and is driven through the exported handler; each CLI mapping stays as a scripted test.

**Domain examples.**
1. `sad_a_reserved_vsock_port_refuses_boot_...` asserts the boot refusal text from the control plane suite.
2. `workload_restart_of_stopped_workload_returns_resumed` splits: the stop-sentinel semantics assert via the control plane; `RestartOutput.outcome` preserving the label and the non-zero exit code assert in the CLI against a scripted `Resumed` answer.
3. `config_file_remains_on_disk_after_serve_shutdown` moves with the `serve` entry or is mapped as in OQ-7.

**UAT scenarios.**
- A node file naming id `edge-eu-1` and region `eu-west` boots a node with those values.
- An invalid node id, a reserved vsock port, an incomplete dataplane section and a missing node file each refuse boot with their own message and leave no trust triple.
- Restart of a declared workload returns `Restarted`; of a stopped one `Resumed`; of an unknown one 404.
- A broken volume pool refuses startup; a healthy pool boots with no refusal event.
- `describe` rendering of a restart-withdrawn nested declaration is asserted without a server.

**Acceptance criteria.**
- [ ] AC3.1 The 7 files (#7, 10, 16, 19, 20, 24, 25) plus the two off-list files `guest_activation_bound.rs` and `nested_virtualization_admission.rs` (OQ-6) no longer start the server; allowlist 25 → 18.
- [ ] AC3.2 The 8 `node_configuration` tests keep their names and assertions in the owning suite.
- [ ] AC3.3 Each split test's CLI assertions and system assertions are listed in a mapping table in the feature artifacts; no assertion appears in neither or both, except an assertion dropped under an approved ruling (a covering test, or a tautology or non-production-state ruling: D4, D28, D29).
- [ ] AC3.4 If the node-file loader is CLI-owned, the loader tests stay in the CLI as host_pure tests (no server) and the boot-refusal-by-node-file claim is recorded as such.

**Outcome KPI.** Who: owners of control-plane boot. Does what: see boot-refusal regressions fail in their own crate. By how much: boot-refusal tests that boot a server from the CLI crate 12 → 0. Measured by: placement-lint listing and nextest list per crate. Baseline: 12 (8 + 4).

### US-CTO-4: VM lifecycle tests live with their owners

`job_id: infrastructure-only`

**Problem.** Fourteen-test files such as `vm_stop_restart_and_vmm_death.rs` and `vm_walking_skeleton.rs` prove stop classification, Landlock confinement, seccomp, reclamation and boot-failure causes, yet sit in the CLI crate and import its serve fixture. `vm_boot_failure_vocabulary.rs` has 17 `render::workload_describe` calls beside residue checks.

**Solution.** System tests move to conformance or the host/worker suite; rendered-wording assertions become pure render tests; shared VM helpers are promoted first.

**Domain examples.**
1. `host_killed_hypervisor_is_a_crash_treated_like_a_crashed_process` moves unchanged to the owner chosen at DESIGN.
2. `confinement_adds_no_new_operator_surface` becomes a pure `render::workload_describe` test.
3. `a_serve_crash_just_after_the_vmm_is_spawned_leaves_nothing_outside_a_scope_boot_reclaims` moves to `overdrive-host`, next to `vmm_launch_in_scope.rs`, with the stand-in hypervisor.
4. `scheduled_vm_workload_reaches_running_when_its_first_firing_becomes_due` keeps `#[should_panic(expected = "RED scaffold")]`.

**UAT scenarios.**
- A guest exit with no agent report is an unreported crash, never Completed.
- A killed hypervisor is a crash; an operator stop consumes no restart budget.
- A VMM that survives a serve restart is reclaimed before serving.
- A missing rootfs is named precisely and leaks no VM resources; the wording renders from a constructed snapshot.
- Declared `cpu = 2000` yields two online guest CPUs.
- A volume written by a guest survives a restart and a killed VMM.

**Acceptance criteria.**
- [ ] AC4.1 Files #13, 14, 15, 31, 33, 34 no longer start the server (6 files; #32 leaves in slice 01); allowlist falls by 6 across slices 05-07 (17 → 11).
- [ ] AC4.2 Each moved system test keeps its name; each render assertion is in a test that calls `render::workload_describe` over a constructed snapshot.
- [ ] AC4.3 Promoted helpers live in one place and no copy remains in the CLI crate once the last CLI importer is gone.
- [ ] AC4.4 The pending RED test stays proven RED (still `should_panic` with its semantic message) after the move.
- [ ] AC4.5 Every moved test runs green on an ordinary native Metal run.

**Outcome KPI.** Who: owners of VM lifecycle. Does what: see their regressions in their own suite. By how much: VM lifecycle system test fns in the CLI crate about 63 → 0. Measured by: nextest list per package. Baseline: about 63 (sweep sum of #13, 14, 15, 31-34).

### US-CTO-5: Vsock and guest-stack tests drive the public API

`job_id: infrastructure-only`

**Problem.** `vsock_fault_matrix.rs`, `vsock_density.rs`, `vsock_walking_skeleton.rs` and `guest_stack_mtls_egress.rs` boot serve through CLI handlers (`deploy`, `describe`, `stop`) and `kill_serve_owner`; `vsock_density.rs` launches 64 VMs, a cohort size that the rules put in a benchmark. `guest_stack_mtls_egress.rs` also carries five pure packet-decoder tests placed in a guest.

**Solution.** These tests are driven through `PublicApi`; the cohort splits into a small fixed case and a benchmark question; the pure decoder tests need no guest.

**Domain examples.**
1. `a_killed_vmm_resets_the_far_end_of_its_flow` drives deploy and stop through `PublicApi`, not `commands::deploy`.
2. `every_vm_at_density_round_trips_through_its_own_attachment` runs on a small fixed VM count; the 64-VM point is decided in OQ-5.
3. `tcp_offload_ambiguity_is_scoped_to_eligible_ipv4_tcp_frames` no longer needs a guest.

**UAT scenarios.**
- A server death resets every far end and the next boot reclaims the VM.
- A guest reset ends the VMM and resets the far end.
- A stalled far reader blocks the sender and the flow resumes in order.
- Serve-down is fail-closed and the next boot reclaims every VM.
- A shutdown signal beats a ready interrupt exactly as before (`serve_lifetime_fail_stop`), with the CLI-owned precedence logic covered per OQ-7.

**Acceptance criteria.**
- [ ] AC5.1 Files #17, 22, 30, 35, 36 no longer start the server; allowlist 11 → 6.
- [ ] AC5.2 The conformance harness exposes kill-and-reboot of the exported handler over the retained data directory; no test uses a CLI helper for it.
- [ ] AC5.3 `vsock_density`'s 64-VM test is moved, replaced by a benchmark, or dropped only as OQ-5 is ruled; none is silently kept at cohort size in a conformance lane.
- [ ] AC5.4 The five packet-decoder tests keep their assertions and their `proptest` case count.

**Outcome KPI.** Who: owners of the guest network. Does what: fail in their own suite. By how much: tests using `commands::deploy`/`describe`/`stop` as the driver inside system tests 21 → 0. Measured by: grep for `overdrive_cli::commands` under system tests. Baseline: 21 (sweep sum of #17, 22, 30, 35, 36; the five decoder tests of #22 are counted although they use no CLI driver).

### US-CTO-6: The operator tunnel contract is proven through the server

`job_id: infrastructure-only`

**Problem.** Twenty-three tunnel tests run `overdrive_cli::commands::tunnel::tunnel` over `tokio::io::duplex` against a real guest, so the server's framing, backpressure, half-close and teardown contract is proven through the CLI client.

**Solution.** The tunnel contract moves to conformance, driven through a raw HTTP/1 upgrade client speaking the tunnel wire; the CLI keeps its argv, help and rendering tests and one scripted `ConnectionLost` mapping.

**Domain examples.**
1. `bulk_transfers_in_both_directions_at_once_are_byte_exact` moves with the 16 MiB each way.
2. `stopping_the_service_ends_an_open_tunnel_with_the_allocation_ended_cause_within_the_bound` keeps its 10 s bound.
3. `shutting_down_serve_with_a_stalled_operator_drops_the_connection_and_reports_connection_lost` splits: server drop in conformance, `CliError::Tunnel{ConnectionLost}` in a scripted CLI test.

**UAT scenarios.**
- An operator reaches a VM service listener and the node gains no listener.
- A stdin end-of-input half-closes and completes a guest consumer.
- A stopped service ends an open tunnel with the allocation-ended cause within 10 s.
- An unknown service, a Job, and a service with no running instance are refused with distinct messages.
- A request that is not an HTTP/1 upgrade is refused before selection.

**Acceptance criteria.**
- [ ] AC6.1 Files #26, 27, 29 and fixtures #28, #18, #9 are gone from the CLI crate (#7 left in slice 03); allowlist 6 → 0.
- [ ] AC6.2 The existing tests of `acceptance/tunnel_cli_surface.rs` are unchanged and still pass.
- [ ] AC6.3 `the_six_failure_classes_print_six_distinct_messages` is split so the CLI-text half is covered by the existing pairwise-distinct-text test and the server-message half by a conformance test; both halves are recorded in the mapping table.
- [ ] AC6.4 `serve_lifetime_support.rs` and `fixtures/standin_hypervisor.rs` are deleted when their last importer leaves.

**Outcome KPI.** Who: owners of the tunnel route. Does what: see regressions in their suite. By how much: tunnel test fns booting a server from the CLI crate 23 → 0. Measured by: placement-lint and nextest list. Baseline: 23.

### US-CTO-7: The rule is enforced and the guidance stops describing a transition

`job_id: infrastructure-only`

**Problem.** `crates/overdrive-cli/CLAUDE.md` § "Test scope" says files "are legacy being moved out under #428; do not copy them", `.claude/rules/testing.md` repeats it at `:53` and `:2133`, and `placement_lint.rs` carries a 36-entry allowlist with a stale comment. After the migration these statements are false.

**Solution.** The allowlist is empty, `placement-lint` is the standing guard, and the guidance states the rule without a transition.

**Domain examples.**
1. A new CLI test calling `run_server` fails `placement-lint` with `cli-test-starts-server` and the remedy text.
2. `crates/overdrive-cli/CLAUDE.md` § "Endpoint resolution" → "Tests" names the one scripted-control-plane helper and no server.
3. `.claude/rules/testing.md` no longer says legacy files remain.

**UAT scenarios.**
- A fresh CLI test that boots the server is rejected by `cargo xtask placement-lint`.
- The workspace passes `the_workspace_cli_tests_hold_to_the_rule` with an empty allowlist.
- No document describes a pending #428 migration.

**Acceptance criteria.**
- [ ] AC7.1 `CLI_SERVER_BOOT_ALLOWLIST` has 0 entries (shape per OQ-8); `placement-lint` reports 0 `cli-test-starts-server` and 0 `stale-cli-server-boot-allowlist` findings.
- [ ] AC7.2 `crates/overdrive-cli/CLAUDE.md` § "Test scope" has no legacy sentence; § "Endpoint resolution" → "Tests" names only the scripted control plane (no running server).
- [ ] AC7.3 `.claude/rules/testing.md:53` and `:2133` carry no migration language; the stale comment at `placement_lint.rs:192` is gone.
- [ ] AC7.4 `grep -rnE '#428|issues/428' crates/overdrive-cli xtask/src/placement_lint.rs .claude/rules` returns no match.

**Outcome KPI.** Who: agents reading the guidance. Does what: find no instruction to copy a server-booting CLI test. By how much: references to a pending migration 8 → 0. Measured by: grep. Baseline: 8 (`CLAUDE.md:41`, `testing.md:53`, `testing.md:2133`, `placement_lint.rs:164,171,192,316,324`).

## Wave: DISCUSS / [REF] Definition of Done (9 items, applies to the feature and to each slice)

1. **Accounting.** The baseline test list (nextest list of every test fn in the 36 files) is committed with its destination; after each slice every baseline test is "moved under its name", "split with each assertion mapped once", "dropped with a named covering test approved by the user" (OQ-4), or "dropped under an approved tautology or non-production-state ruling" (D4, D28, D29). Tests lost without an approved mapping: 0.
2. **No server boot.** No file under `crates/overdrive-cli/tests/` starts the server; `cargo xtask placement-lint` reports 0 `cli-test-starts-server`.
3. **Allowlist.** `CLI_SERVER_BOOT_ALLOWLIST` shrinks by the slice's stated count and is empty at the end.
4. **Placement.** Every moved or new test declares its placement in the same commit; guest tests are never `native_launcher`; `placement-lint`, `conformance-lint`, `dst-lint` are clean.
5. **Driving boundary.** No test spawns the binary; conformance and owner-crate tests never call CLI handlers; CLI tests start no server.
6. **Evidence.** Each moved real-guest test ran green on an ordinary native Metal run (`substrate=native`); the full suite of every touched crate ran green (`--features integration-tests,kvm-tests --no-fail-fast`) before the slice's review round.
7. **Review.** Each slice passed its code review round (adversarial, subtractive, bug hunter, security, performance) with no open blocker.
8. **Guidance and naming.** `crates/overdrive-cli/CLAUDE.md` and `.claude/rules/testing.md` describe the rule without a transition (US-CTO-7); `.claude/rules/domain-naming.md` holds for everything added.
9. **No untracked scope.** No new test lane, xtask subcommand, fixture crate or benchmark family exists without user approval; no deferral or scope limitation exists without a user-approved issue number.

## Wave: DISCUSS / [REF] Outcome KPIs

Objective: every test sits with the behaviour it proves, so a failure names its owner and the CLI crate stops being the precedent for system tests.

| # | Who | Does what | Target | Baseline | Measured by | Type |
|---|---|---|---|---|---|---|
| K1 | Agents and engineers adding a test | cannot add a CLI test that boots the server | allowlist entries 36 → 0; `cli-test-starts-server` findings 0 | 36 | `placement-lint` | Leading |
| K2 | Marcus reviewing the migration | loses no test | tests lost 0 of 174 baseline fns; every assertion mapped once or dropped under an approved ruling | 174, pinned in `distill/baseline-inventory.md` (no baseline recorded by the precedent) | accounting table vs `nextest list` | Guardrail |
| K3 | CLI crate test runs | need no guest | every file under `crates/overdrive-cli/tests/` is host_pure or gone: CLI test files with a guest or kvm placement (the 33 test-bearing files of the 36, the two off-list server-booting files, and the two A7 files `workload_describe.rs` and `guest_end_observed_real_vmm.rs`) → 0 at close-out | the files named, counted from the placement declarations | placement declarations | Leading |
| K4 | Agents reading guidance | find no pending-migration language | references 8 → 0 | 8 | grep | Leading |
| K5 | Owners of server behaviour | see regressions fail in their own crate | system test fns driven through CLI handlers 132 → 0 | 132, derived from the 174 baseline: the 82 whole moves to conformance, 27 to the control plane, 5 to host, and the 18 splits (whose system part moves) | grep `overdrive_cli::commands` under system tests | Leading |

Guardrails: the default host lane stays under its 60 s per-test budget; every existing placement kind keeps its meaning; no new `#[ignore]` without a named missing resource.

Measurement plan: K1 and K3 per slice from `placement-lint` and the placement records; K2 from the accounting table at each slice's review; K4 and K5 by grep at the close-out.

## Wave: DISCUSS / [REF] Definition of Ready (hard gate)

Evaluated per story. All items pass for US-CTO-1 to US-CTO-7. The table is a superset of the canonical 8 DoR items: it adds the KPI row (item 9) and the JTBD traceability row.

| Item | Result | Evidence |
|---|---|---|
| 1 Problem in domain language | PASS | each story names the file and the failure it causes |
| 2 Persona | PASS | Marcus plus implementing agents |
| 3 3+ domain examples with real data | PASS | real file and test names (infrastructure work: the data is the tests) |
| 4 UAT 3-7 scenarios | PASS | 4-6 each |
| 5 AC from UAT | PASS | |
| 6 Right-sized | PASS by reference | US-CTO-2, 3 and 4 span more than 3 days (slices 02, 03 and 05 are over the limit); the user's OQ-1 ruling (a) accepted one feature in ten slices, and each over-limit slice has a by-file cut line (never half a file) |
| 7 Technical notes | PASS | importer graph, fixtures, placement |
| 8 Dependencies tracked | PASS | slice order follows the importer graph |
| 9 KPIs | PASS | K1-K5 |
| JTBD traceability | PASS | `infrastructure-only` + rationale on every story |

Process note for the reviewer: Dimension 0 (Elevator Pitch) would block a slice made only of `@infrastructure` stories. D4 rules this feature infrastructure-only; the orchestrator should confirm that this ruling overrides Dimension 0 for the gate (OQ-9).

## Wave: DISCUSS / [REF] Pre-requisites and risks

- Existing: `tests/conformance` harness, `PublicApi`, `VmLifecycleWorld`, `RouteNode`, `overdrive-testing` guest kit and `vm_fixture`, native Metal runner, `placement-lint`.
- Risk R1 (high): the conformance harness lacks the pieces the system tests need (kill/reboot serve, public-API `describe`/restart/node, upgrade client, `RemotePeer`/capture guards). Mitigation: slice 01 proves the first two before 40+ tests depend on them.
- Risk R2 (medium): promoting shared helpers while CLI importers remain forces a temporary duplicate. Mitigation: OQ-3.
- Risk R3 (medium): a split silently drops an assertion. Mitigation: the accounting table and DoD item 1.
- Risk R4 (medium): real-guest tests move to a harness with no `kvm-tests` feature; a test that quietly runs without a guest passes vacuously. Mitigation: each moved real-guest test is shown RED-then-GREEN on native Metal (SC6).
- Risk R5 (low): the lint misses a cross-module reach (OQ-6).

## Wave: DISCUSS / [REF] Open questions for the user

**OQ-1. Confirm one feature with ten slices.**
- Context: 36 files, about 165 tests, six crates; the scope gate calls this oversized.
- Problem: the user must confirm the split before DESIGN, but the done condition (allowlist empty) and the shared fixtures are one unit.
- Options: (a) one feature, ten slices as proposed; (b) several features, one per slice group, each with its own directory and wave cycle; (c) keep one feature and cut slices 02, 05, 09 further.
- Recommendation: (a). Fixtures and helpers cross slices, so separate features would duplicate DESIGN; cut 02/05/09 at DESIGN if sizing demands.

**OQ-2. A shared scripted-control-plane helper (new test support).**
- Context: five CLI tests copy the same recipe (mint CA, rustls config, one axum route, trust triple).
- Problem: slice 02 needs JSON 200/400/404/409, NDJSON streams and a second-CA server; copying again makes seven-plus copies. A shared helper is new test support, which only the user may add.
- Options: (a) a CLI-private module under `crates/overdrive-cli/tests/` (single consumer, so local per `development.md` § "overdrive-testing"); (b) `overdrive-testing`; (c) keep copy-pasting.
- Recommendation: (a).

**OQ-3. Where shared fixtures and harness additions live.**
- Context: the moved tests need, beyond today's conformance harness: kill-and-reboot of the exported handler; `PublicApi` `describe`/restart/node calls; a `Lane`-like world with `RemotePeer`, packet-capture and ephemeral-range guards; an HTTP/1 upgrade tunnel client; promoted VM helpers (`TeardownBound`, `write_toml`, `build_spin_binary`, `stage_rootfs_with_extra_binary`, `vm_job_toml`). Single-owner VM tests could instead go to host or worker (worker has no `kvm-tests` feature; host and control plane do).
- Problem: helpers imported by files that leave in different slices must exist in a place both the CLI crate and the destination can import, or be duplicated for a while. Each addition is new test support.
- Options: (a) promote shared helpers to `overdrive-testing` (meets its two-crate promotion rule) and build the `Lane`-equivalent in the conformance crate; (b) move each importer cluster in a single slice and build everything in conformance, accepting bigger slices; (c) route single-owner tests to host/worker/control-plane and keep only cross-owner tests in conformance.
- Recommendation: (a) combined with (c): cross-owner contracts in conformance, single-owner contracts in the owning crate, shared helpers in `overdrive-testing`. DESIGN pins the per-test home and lists each addition for approval.

**OQ-4. Policy on server-half assertions the CLI tests duplicate.**
- Context: several CLI tests assert things a control-plane test already covers (`http_client.rs` node_list and round-trip; `endpoint_from_config.rs` `Inserted`; tunnel refusal messages vs `tunnel_refusals.rs`).
- Problem: "each moved test keeps its exact assertions" conflicts with deleting a duplicate; deleting loses a test unless covered.
- Options: (a) move every assertion, accept duplicates; (b) drop an assertion only where a named existing test asserts the same observable, with a list the user approves at DESIGN; (c) drop duplicates freely.
- Recommendation: (b).

**OQ-5. `vsock_density.rs` is cohort-shaped (64 VMs).**
- Context: `ATTACHMENTS = 64`, 600 s bounds, no percentile; `testing.md` says size a conformance contract by distinct paths and put cohorts in a benchmark.
- Problem: the 64-VM density point has no lane that fits it today; a benchmark family is new scope and needs approval.
- Options: (a) keep a small fixed case (2-4 VMs: unique addresses, unique CIDs, serve-down fail-closed) in conformance and move the 64-VM point to a new benchmark family; (b) same small case and drop the 64-VM point (needs approval, one test lost); (c) keep 64 in conformance (breaks the rule).
- Recommendation: (a). Also confirm the borderline cases (1,100 UDP sockets, 16 MiB and 1 GiB tunnel streams) stay as single deterministic cases.

**OQ-6. Files outside the issue list.**
- Context: `guest_activation_bound.rs` imports `nested_virtualization_restart::{boot, deploy_job, recording_vmm, vm_job}` and so boots the server, but the lint's token rule does not see it. `nested_virtualization_admission.rs` (Sim-based, asserts `CliError` from `deploy`) did not match any boot token; unverified. `serve_lifetime_support.rs` and `standin_hypervisor.rs` become dead.
- Problem: "no test under `crates/overdrive-cli/tests/` starts the server" is wider than the token lint.
- Options: (a) move `guest_activation_bound.rs` with slice 03 and delete the two dead helpers with their last importers; no lint change; (b) also extend the lint to follow cross-module reach (new xtask scope); (c) leave `guest_activation_bound.rs`.
- Recommendation: (a); DESIGN checks `nested_virtualization_admission.rs`. Treat (b) as a separate proposal if you want it.

**OQ-7. Who owns the CLI's `serve` surface?**
- Context: `serve_probe_refusal.rs` and `serve_lifetime_fail_stop.rs` exercise `commands::serve` (the `ProbeRefused` mapping, `ServeLifetime` signal precedence, exit 0/1, a 10 s bound on an injected clock), and `node_configuration.rs` depends on where the node-file loader lives. Conformance cannot call CLI code.
- Problem: if the CLI owns that logic, a test of it is a CLI-surface test, but it needs a server handle to drive it.
- Options: (a) DESIGN checks whether `ServeLifetime` and the probe mapping can be driven with a scripted handle in the CLI (host_pure) while supervisor, nft and node-file behaviour move to the owner; (b) leave the CLI-owned parts unproven (not acceptable under SC1); (c) keep these files as legitimate CLI tests that boot the server and remove them from the rule (changes the done condition).
- Recommendation: (a); if no scripted handle can be built without new production surface, surface it as a design gap, not a deferral.

**OQ-8. Shape of the allowlist at the end.**
- Context: the issue says the list is empty; an empty list leaves a const, a stale rule and three allowlist-only tests with nothing to report (`an_allowlisted_file_that_starts_the_server_passes`, `..._no_longer_starts_the_server_is_stale`, `..._is_gone_is_stale`).
- Options: (a) keep an empty const; (b) delete the const, the stale rule and those tests, and rewrite the two tests that use it as a prop; keep `the_workspace_cli_tests_hold_to_the_rule` with no allowlist.
- Recommendation: (b), as the removal half of "correct and no more than correct". It changes the lint's shape, so it needs your approval.

**OQ-9. Elevator Pitch gate for an infrastructure feature.**
- Context: D4 sets every story infrastructure-only; `nw-po-review-dimensions` Dimension 0 blocks a slice with no user-visible story.
- Problem: the reviewer will return BLOCKED unless told D4 overrides it.
- Options: (a) record in the feature artifacts that D4 waives Dimension 0 for this feature; (b) attach an operator-visible story (none exists; would be invented scope).
- Recommendation: (a).

## Wave: DISCUSS / [REF] User rulings (2026-12-28)

- **OQ-1:** (a). One feature, ten slices.
- **OQ-2 to OQ-9:** the recommendation stands for each.
  - OQ-2 (a): a CLI-private scripted-control-plane helper.
  - OQ-3 (a)+(c): cross-owner contracts go to conformance and single-owner contracts to the owning crate. Shared helpers go in `overdrive-testing`, and DESIGN lists each addition.
  - OQ-4 (b): an assertion is dropped only where a named existing test covers it, from a list approved at DESIGN.
  - OQ-5 (a): a small fixed case goes to conformance, and the 64-VM point goes to a new benchmark family. The borderline single cases stay as they are.
  - OQ-6 (a): `guest_activation_bound.rs` moves with slice 03. The dead helpers are deleted together with their last importers, and the lint does not change.
  - OQ-7 (a): DESIGN checks whether a scripted handle can drive the CLI-owned `serve` logic. A need for production surface returns to the user as a design gap.
  - OQ-8 (b): the allowlist const, the stale rule and the allowlist-only tests are deleted. The workspace guard test stays.
  - OQ-9 (a): D4 waives the PO-review Dimension 0 for this feature.

## Wave: DISCUSS / [REF] Out of scope

- Any operator-visible behaviour change; any new production API. The only production change is the private `run_with` in `serve_lifetime.rs` plus the deletion of the test-only `Kill` path (Gap 1).
- The EDD expectations and benchmark families (only OQ-5 may propose one).
- Rewriting `acceptance/*` pure CLI-surface tests that already start no server.
- Extending `placement-lint` to follow cross-module reach (OQ-6 option b).
- Per-test performance or kernel-matrix changes.

No deferral or scope limitation is introduced; no GitHub issue is proposed. If DESIGN finds a test that cannot move, it returns as a design gap to the user, not as a deferral.

## Wave: DISCUSS / [REF] Wave-decisions summary

- Scope: PASS-with-split. One feature, ten slices, 36 → 0 allowlist entries; slice 10 is the only slice that does not shrink the list.
- Inventory: 3 fixtures, 4 CLI-S rewrites, 14 mixed or split, 8 whole moves to conformance, 5 whole moves to an owner, 2 VM moves whose home DESIGN pins. One benchmark-shaped file. About 165 test fns.
- Order: learning leverage bounded by the importer graph: 01 proves the conformance real-guest lane, 02 the scripted control plane, 03 server contracts without a CLI, then the VM families, vsock, and the tunnel with the fixtures last.
- Artifacts: this file and `slices/slice-01` to `slice-10`. `jobs.yaml` and journeys unchanged (infrastructure-only; the placement journey already states the rule).
- Hand-off to DESIGN: pin each test's destination (OQ-3), approve the new test support (OQ-2, OQ-3), rule on OQ-4 to OQ-9, and read the `n/r` placements.

## Wave: DESIGN / [REF] Design summary

Wave: DESIGN (2026-12-28). Mode: propose. Scope: application/components, all priorities. Infrastructure feature: no production behaviour, port, wire format or persisted state changes (D1); the only production-adjacent edits are deletions in `xtask/src/placement_lint.rs`, guidance text, and the Gap 1 resolution in `overdrive-cli/src/commands/serve_lifetime.rs` (a private `run_with` plus the deletion of the `Kill` path). The user's DISCUSS rulings (OQ-1 to OQ-9) are applied as accepted and not re-asked. Status: ACCEPTED (see "User approvals"). The per-test destinations are the details that work out the approved OQ-3 ruling.

## Wave: DESIGN / [REF] User approvals

2026-12-28, the user: "approve everything, do everything." This approves, as written in this DESIGN section:

- the resolution of Design gap 1 (the private parameterisation of the serve-lifetime owner and the deletion of the `Kill` path);
- Additions A1 to A7 as narrowed in "Additions" (A3 without `overdrive-netlink`; A4 without a package-wide group entry; A5 as one profile with a wall-time metric);
- the per-test destinations in the destination table, including each split;
- the duplicate-assertion drop list D1 to D30 (OQ-4 (b));
- the revisions to DISCUSS contracts in "Changed Assumptions" and the slice changes in `design/upstream-changes.md`.

No decision remains open for the user.

**Placement rule applied (from OQ-3 (a)+(c) and `testing.md` § "Root-level system conformance"; no ADR needed, the rule already exists):**

| The contract a test asserts | Home |
|---|---|
| Argument parsing, rendering, `CliError` mapping of a control-plane answer | `overdrive-cli`, against the scripted control plane (host_pure, no guest) |
| A refusal `serve` makes before it starts the server (probe, node file) | `#[cfg(test)]` module of `crates/overdrive-cli/src/commands/serve.rs` (calls `run_with_adapters`, starts no server; the crate default `overdrive_test_default!(host_pure)` at `src/lib.rs:16-20` places it) |
| One production owner, Sim or in-process composition (handler, boot refusal, admission, persisted intent, status wire) | the owner crate's `tests/integration/` (control plane: `guest = "cgroup-default"` when it calls `run_server` over `NodeAdapters::host`, as `submit_round_trip.rs` does) |
| One production owner needing a real hypervisor/kernel fact and no control plane | `overdrive-host` `tests/integration/` under `kvm-tests` (`vsock_vmm_device.rs:701` pattern) |
| Two or more owners (reconciler + worker + host + store + guest) observed through the exported handler, started in-process, with real guests or real kernel state | `tests/conformance/tests/<stem>.rs`, `#[overdrive_test(guest = "cgroup-default"[, profile])]`, gated `integration-tests` only (conformance has no `kvm-tests`, and the guest placement supplies KVM) |
| Test-support code with no production owner (packet decoder) | `overdrive-testing` |

Conformance file stems equal the source stems so `-E 'test(<stem>)'` selection survives (SC1); the one rename is `vm_reclamation_tier3` to `vm_reclamation`. Test fn names are kept wherever a whole test moves; a split test keeps its name on the part that carries the dominant assertions, and DISTILL pins the exact name of each other part.

## Wave: DESIGN / [REF] Existing system analysis (what was read)

- Importer graph, all 85 `.rs` files under `crates/overdrive-cli/tests/`, and the lint's blind spots: two files outside the list start the server transitively and the token lint misses both: `integration/guest_activation_bound.rs` (via `nested_virtualization_restart::boot` to `serve_fixture::serve_with_vm`) and `integration/nested_virtualization_admission.rs` (via `node_configuration::boot_with_node_file` to `serve_fixture::serve`). **OQ-6 confirmed: `nested_virtualization_admission.rs` boots the server (5 tests); it moves with slice 03 beside `node_configuration.rs`.** No other file outside the list starts the server (`guest_end_observed_real_vmm.rs`, `workload_describe.rs`, `deploy_stream_request_timeout.rs` and the other `acceptance/*` files were traced and do not; `serve_lifetime_support.rs` takes an already-booted handle).
- Placements the sweep recorded `n/r`: `serve_probe_refusal.rs` and `submit_jq_pipeline.rs` carry `guest = "cgroup-default"`; `vm_crash_mid_launch.rs`, `vm_resources_sizing.rs` carry `guest = "cgroup-default", profile = "nested-launch-rustc"` with `kvm-tests`; `volume_survives.rs` carries `profile = "volume-pool"`.
- Corrections to the DISCUSS inventory: `public_ingress_gateway.rs` has 9 test fns (not 8); `vm_stop_restart_and_vmm_death.rs` has 15 (not 14); `vm_boot_failure_vocabulary.rs` has 10 live plus 1 RED. Total test fns in the 33 test-bearing files: 167, plus 7 in the two off-list files (174). DISTILL pins the `nextest list` baseline.
- Existing precedent for every destination was read: `tests/conformance` (`vm_lifecycle.rs` `VmLifecycleWorld`, `lib.rs` `PublicApi`, `DirectHandlerHarness`, `route_reference.rs` `RouteNode`), control plane `tests/common/node_adapters.rs`, `overdrive-testing` modules, the benchmark crate and `benchmarks/catalogue.md`.
- Grounding check (`development.md` § "Ground the premise"): the removed state is real (the 36-entry allowlist); every moved test's premise is a production path except `walking_skeleton`'s `replicas_running == 0`, a race-window state no production path holds, which is dropped (V7, D29).

## Wave: DESIGN / [REF] Reuse Analysis (mandatory)

Every item the destination needs is matched to an existing equivalent first. "Contract shape" is the effect-isolation classification (`bounded-change` = declared mutation set within a stated universe; `pure` = return-only).

| New or changed item | Existing equivalent (path) | Decision | Home | Consumers | Contract shape, universe, assertion mechanism |
|---|---|---|---|---|---|
| Scripted control plane (OQ-2) | three inline copies: `integration/route_withdraw_error_mapping.rs:47-79`, `integration/workload_delete_stream_end.rs:54-87`, `acceptance/service_kind_vm_workloads.rs:249-303`; `#[path]` include precedent `integration.rs:26-27` (`issue_fault_store`) | NEW module that the three copies are re-pointed to; included by `#[path]` from both entrypoints | `crates/overdrive-cli/tests/common/scripted_control_plane.rs` (CLI-private, single consumer crate, per `development.md` § "overdrive-testing" promotion rule) | every CLI-S test (about 40) | bounded-change: one loopback listener plus one tempdir holding a trust triple; universe = that tempdir and port; assertion = the helper records every request it served, and aborts the listener on Drop. Pinned constraints: (a) the TLS config comes from `load_server_tls_config(&mint_ephemeral_ca())`, the production constructors, with the type left inferred; (b) the helper never spells the identifier `ServerConfig` and names no boot token (`run_server`, `run_with_adapters`, `serve::run`), because `starts_server` counts `ServerConfig` in any file that names `overdrive_control_plane`, which this helper must (it imports `tls_bootstrap`); (c) the upgrade route (A1) is served through the same axum-server stack as the JSON routes, so no rustls `ServerConfig` is written by hand; if V6 forces a raw tokio-rustls listener it takes the inferred config from (a) and spells no `ServerConfig` either. `placement-lint` run on the helper is the check. |
| `TeardownBound` | `integration/vm_walking_skeleton.rs:611` (8 CLI importers: 15, 17, 21, 26, 27, 29, 35, 36; all leave) | NOT PROMOTED. No destination consumes it: it kills workload cgroup scopes of a body that panicked and hung, so nothing outlives the run on the host; a guest-placed body runs in a fresh guest per test and the guest is the isolation boundary (`testing.md` § "Test placement"), so those scopes die with the guest, and `GuestWorld` already observes cleanup through `CleanupObservation`. Each moved file simply drops it. The CLI copy stays for the files still in the CLI: slice 05 relocates it into `vsock_support.rs` with the other CLI-only helpers (the slice-order mechanism), and it is deleted with `vsock_support.rs` in slice 09 | n/a | n/a | n/a (supersedes the OQ-3 promotion list, see Changed Assumptions) |
| VM image staging and guest-binary builders (`stage_rootfs_with_extra_binary[ies]`, `build_spin_binary`/`build_static_binary`, `seal_packet_socket`, `PACKET_SOCKET_SEAL_SETTLE`) | `overdrive_testing::vm_fixture` (`VmFixture`, `stage_guest_base_image`, `default_staging_root`, `preflight_kvm_capability`); five CLI files carry private duplicates | EXTEND `vm_fixture` | `overdrive-testing/src/vm_fixture.rs` | conformance VM tests, `overdrive-host` confinement tests, CLI until it leaves | bounded-change: writes under a caller-supplied tempdir (loop mount via `losetup`/`mount`); universe = that dir |
| `shared_staging_root`, `server_tmp_on_staging_root` | `vm_fixture::default_staging_root()` exists; `VmLifecycleWorld::boot` already builds `tempdir_in(default_staging_root())` inline | REUSE the existing fn; no new item | n/a | CLI importers re-pointed | pure |
| `/proc/<pid>` and VMM-process readers (`proc_status_ids`, `proc_limit`, `proc_cmdline_args`, `thread_seccomp_mode`, `thread_names`, `find_cloud_hypervisor_pid`, `hypervisor_argv_for_alloc`, `vsock_cid`, `process_alive`, `wait_process_gone`, `no_cloud_hypervisor_process_running`) | none shared: `vsock_support.rs` and `vm_walking_skeleton.rs` hold them `pub(super)`; `overdrive-testing/src/vsock.rs` has listener and `wait_ready` only | NEW module | `overdrive-testing` module `vmm_process` | `overdrive-host` confinement tests (5), conformance (reclamation, vsock, volumes) | pure readers of `/proc` (read-only universe) |
| Packet capture decoder (`CapturedFrame`, `PacketAuxData`, `PacketStatistics`, `FlowTuple`, `parse_tcp_segment`, `scan_frames`, `WireCapture`, synthetic frame builders) | defined only in `guest_stack_mtls_egress.rs:451-1065`, no production owner; `vsock_support.rs` `PacketCapture` is a second, different AF_PACKET implementation | MOVE UNMODIFIED, with its 4 synthetic tests (`synthetic_d7_accounting_rejects_competing_capture_counts` is dropped, D28) | `tests/conformance/src/wire_capture.rs` (single consumer crate: the decoder has one consumer file, so it is not promoted to `overdrive-testing`); its tests are a `#[cfg(test)]` module of that file, placed by `overdrive_test_default!(host_pure)` in `tests/conformance/src/lib.rs` (the lib test binary holds no guest test) | conformance egress test; its own 4 tests | decoder: pure; `WireCapture::start`: bounded-change (opens an AF_PACKET socket on a named interface) |
| Guest world (the `Lane` equivalent: serve boot, guest kit image, `RemotePeer`, console capture, deploy/stop/rows/kill/reboot/shutdown) | `tests/conformance/src/vm_lifecycle.rs` `VmLifecycleWorld::boot` (production composition, `assert_kvm_substrate`, `expect_forwarder_module`, `GuestKit`); `DirectHandlerHarness` (retained dirs, graceful restart) | EXTEND: factor the boot out of `VmLifecycleWorld` into one function both worlds call; NEW `GuestWorld` on top | `tests/conformance/src/guest_world.rs` | about 70 conformance tests | bounded-change: server on loopback, tempdir on the staging filesystem, guests; universe = its tempdir + the host scopes `CleanupObservation::capture` already lists; assertion = `tear_down` returns the shutdown result and cleanup is observed restored. **Contract: `GuestWorld::boot` calls `assert_kvm_substrate()` and `expect_forwarder_module()` so a moved test cannot pass without a guest (R4).** |
| Kill and reboot of the exported handler | none in conformance; `ServerHandle::kill_for_test` (`overdrive-control-plane/src/lib.rs:3120`, `pub`, `#[doc(hidden)]`, `cfg(any(test, feature = "integration-tests"))`), already used by CP tests (`guest_attachment_pool_per_server.rs:219`, `workload_deletion/support.rs:692`) | REUSE; `GuestWorld::kill` calls it, `GuestWorld::reboot` calls `run_server` again over the retained data and config dirs | `tests/conformance/src/guest_world.rs` | slices 01, 05-08 | bounded-change: the retained data dir; no new production API |
| Public-API describe, restart, node surface | `PublicApi` (`tests/conformance/src/lib.rs:420-557`): `get`, `delete`, `delete_accepting`, `post_json`, `submit_workload`, `one_replica_running`, `stop_workload`; `RouteNode::restart` wraps `POST /v1/workloads/{id}/restart`; `VmLifecycleWorld` parses `AllocStatusResponse` itself | EXTEND `PublicApi` with a typed `alloc_status(job) -> AllocStatusResponse` (`GET /v1/allocs?job=`, what the CLI `describe` handler does) and `restart_workload(id)`. No node or cluster call: the cluster and node server halves go to the control plane | `tests/conformance/src/lib.rs` | conformance | pure client; same shape as the two additions the route-reference feature made (`from_trust_config_without_timeout`, `delete_accepting`). The two existing copies of this code delegate to the new methods: `RouteNode::restart` (`route_reference.rs:630`) and the `restart_workload` of the gateway world (`gateway.rs:1642`) call `PublicApi::restart_workload`, and `VmLifecycleWorld`'s `AllocStatusResponse` parsing (`vm_lifecycle.rs:389`) calls `PublicApi::alloc_status`; no second implementation of either request remains |
| Raw HTTP/1 upgrade tunnel client | `PublicApi` builds an mTLS reqwest client without `http1_only()`; the CLI client is `overdrive-cli/src/http_client.rs:301-328` (reqwest `http1_only`, no timeout, `resp.upgrade()`); frames are `overdrive_control_plane::tunnel::wire::{TunnelFrame, FrameDecoder, encode_frame}` (pub, `tunnel/wire.rs`) | NEW, reusing the pub wire module | `tests/conformance/src/tunnel_client.rs` (NOT `overdrive-testing`: it has no reqwest or hyper and gains no other consumer; the control-plane refusal tests need only a plain reqwest GET) | the three conformance tunnel files | bounded-change: one mTLS connection per session; `Drop` ends it. Pinned public shape: `UpgradeClient::from_trust_config(&Path) -> Result<Self, String>`; `open(&self, workload: &str, port: u16, alloc: Option<&AllocationId>) -> Result<TunnelSession, Refusal>` with `Refusal { status: u16, body: ErrorBody }`; `TunnelSession` splits into a writer (`send_data(&[u8])` chunked at 64 KiB, `half_close()`) and a reader returning `Option<TunnelFrame>` where EOF with no `END` is distinct from `END`, so "closed without END" is assertable; dropping the session is the vanished operator |
| Conformance guards (`EphemeralRangeGuard`, `UplinkGuard`, `PacketCapture`, `socket_rows`, `assert_population_*`, `remote_mtls_round_trip`, `prepare_remote_identity`, `ConsoleCapture`, `V6SpiffeVerifier`) | `vsock_support.rs`; `overdrive_testing::netns::{NetNs, ThreeIfaceTopology}`, `cidr_lease::TestCidrLease`, `guest_app::RemotePeer`, `dns_upstream::*` already exist | MOVE; `UplinkGuard` is built on the existing `NetNs`/`TestCidrLease` fixtures instead of carrying its own `ip` shell-outs (`tests/conformance/CLAUDE.md` forbids `ip` as the default mechanism). `PacketCapture` moves unmodified and stays distinct from `WireCapture`: the two oracles answer different questions. `PacketCapture` (consumer: `vsock_walking_skeleton`) classifies individual frames on the uplink and `lo` to assert "TLS 1.3 records and no cleartext" and "no frame carries the tuple", with a loss counter; `WireCapture` (consumer: the egress file) reassembles streams by sequence space and accounts exact capture counts. Each has one consumer, so neither is generalised into the other | `tests/conformance/src/guest_stack.rs` (single consumer crate) | slices 08-09 conformance | each guard: bounded-change with an exact Drop/`finish` restore (`ip_local_port_range`, uplink links, AF_PACKET fds) |
| Control-plane VM-ports override and node-file boot | `tests/common/node_adapters.rs`: `test_config`, `node_adapters`, `node_adapters_with_host_dataplane`, `boot_adapters`, `boot`; no Sim VMM or `load_node_config` helper | EXTEND with one VM-ports builder, `node_adapters_with_vm(&config, VmPorts)`; `boot_with_node_file` (node file through the pub `load_node_config`, then `run_server`) builds its adapters through `node_adapters`/`node_adapters_with_vm`, and the module in the next row's `boot` is a thin caller of the same builder. There is exactly one place in the CP test tree that replaces `vm.vmm`/`vm.beacon` | `crates/overdrive-control-plane/tests/common/node_adapters.rs` | CP tests of slices 03, 05, 07 | bounded-change over `data_dir` (documented restart pattern) |
| CP-local helpers `boot`, `deploy_job`, `recording_vmm`, `vm_job` (exported today by `nested_virtualization_restart.rs` to `guest_activation_bound.rs`) | same file | MOVE together as a module private to the control-plane test binary; its `boot` calls `node_adapters_with_vm` (previous row), it does not re-implement the VM-ports replacement | `crates/overdrive-control-plane/tests/integration/` helper module | the two moved tests | pure builders plus a recording `Vmm` double |
| Gateway fault store | `overdrive-control-plane/tests/common/issue_fault_store.rs` (already CP-owned; the CLI `#[path]`-includes it) | REUSE in place; the CLI include is deleted with its last user | n/a | CP gateway-status tests | unchanged |
| Stand-in hypervisor | `crates/overdrive-cli/tests/fixtures/standin_hypervisor.rs` (single importer, `vm_crash_mid_launch.rs:46`) | MOVE with its only consumer | `tests/conformance/tests/fixtures/standin_hypervisor.rs` | one test | none (source text compiled in the guest) |
| `vsock-density` benchmark family (OQ-5) | `crates/overdrive-bench-families/src/families/vm_lifecycle.rs` (native substrate, `healthy-concurrency-4` profile exists) | NEW family modelled on it (one profile, one wall-time metric) | see "OQ-5" | `cargo xtask metal run --benchmark vsock-density` | n/a |

## Wave: DESIGN / [REF] Destination table (36 files + `guest_activation_bound.rs` + `nested_virtualization_admission.rs`)

Codes: CONF = `tests/conformance/tests/<stem>.rs`; CP = `crates/overdrive-control-plane/tests/integration/`; HOST = `crates/overdrive-host/tests/integration/`; CLI-S = `crates/overdrive-cli/tests/` against the scripted control plane or pure render (host_pure, no guest); CLI-U = `#[cfg(test)]` module in `crates/overdrive-cli/src/`; TEST = `overdrive-testing`; DROP = assertion removed, covered by a named test (see "OQ-4"); Sn = slice. Paths in "owner evidence" are production code unless marked "(test)". CONF placement is `guest = "cgroup-default"` with the profile of the source test unless noted; `kvm-tests` file gates are dropped at CONF (see the contract on `GuestWorld::boot`). CP placement is `guest = "cgroup-default"` for a test that calls `run_server` over `NodeAdapters::host`, `placement!(host_pure)` for an in-process handler test with no boot.

### Slice 01: conformance real-guest lane (adds the guest world, kill/reboot)

| Source (file::test, line) | Destination | Owners and evidence | Placement | Sn |
|---|---|---|---|---|
| `guest_public_dns.rs`: `a_vm_guest_resolves_a_public_name_through_its_default_resolver_and_connects` (105), `the_dev_boxs_usual_names_resolve_and_a_nonexistent_name_fails_definitely_and_promptly` (143), `an_upstream_answer_in_the_mesh_frontend_range_never_reaches_the_guest` (180), `with_the_upstream_unreachable_the_guest_lookup_ends_with_a_definite_error` (223) | CONF `guest_public_dns.rs` (all 4, assertions unchanged; `PROMPT_MS = 1000` per-lookup ceiling kept) | control-plane `DnsResponder` (`dns_responder/responder.rs:200`), guest, host resolver; support types already in `overdrive-testing` (`dns_upstream`, `guest_app::RemotePeer`) | profile `nested` | S1 |
| `nested_virtualization_guest.rs`: `an_opted_in_guest_creates_a_vm_and_a_plain_guest_on_the_same_node_cannot` (56), `sad_a_plain_guest_on_an_undeclared_node_has_no_virtualization_flag_and_does_not_hang` (101) | CONF `nested_virtualization_guest.rs` (both); node file applied through the pub `overdrive_control_plane::load_node_config` (`node_config.rs:43`), no CLI code; the refusal arrives as an HTTP status from `PublicApi.submit_workload` | control-plane node-config and admission; worker VM launcher (`nested=on`) | profile `nested` | S1 |
| `vm_crash_mid_launch.rs`: `a_serve_crash_just_after_the_vmm_is_spawned_leaves_nothing_outside_a_scope_boot_reclaims` (171) | CONF `vm_crash_mid_launch.rs` (whole; NOT split to HOST: `overdrive-host` has no control-plane dependency, so no serve and no second boot there). Crash = `GuestWorld::kill` (`ServerHandle::kill_for_test`); reboot = `GuestWorld::reboot` | host `CloudHypervisorVmm::with_binary`, control-plane boot reclamation (`vm_reclamation_boot.rs`), worker driver; CID claim | profile `nested-launch-rustc` | S1 |

### Slice 02: scripted control plane, CLI surface (helper lands here)

| Source | Destination | Owners and evidence | Placement | Sn |
|---|---|---|---|---|
| `acceptance/service_kind_vm_workloads.rs`: `detached_service_deploy_forwards_vm_driver_without_parallel_request_shape` (312) | split: CLI-S (`output.workload_id`, "Accepted." from a scripted 200) AND CP (persisted `WorkloadIntent::Service.driver == WorkloadDriver::Vm{command,args,kernel,rootfs}` read back from the store; no existing test reads it: core `service_kind_vm_workloads.rs:80` is the pure round-trip only) | CLI deploy; control-plane `submit_workload` plus `LocalIntentStore`; `submit_round_trip.rs:231` is the Job-shaped sibling | CLI-S host_pure (module `placement!(host_pure)` already); CP `guest = "cgroup-default"` | S2 |
| same file: `streaming_service_deploy_has_driver_projection_parity_with_detached_lane` (334), `streaming_service_success_summary_orders_one_accepted_before_one_stable` (363) | stay CLI-S; the inline `spawn_*_stream_server` copies are replaced by the helper | CLI | host_pure | S2 |
| `cluster_and_node_commands.rs`: `cluster_status_against_in_process_server_returns_typed_output_with_reconciler_registry` (106) | split: CP (`mode == "single"`, `region == "local"`, broker `queued == 0` and `cancelled == 0` after settle, and the reconciler registry contains `noop-heartbeat`, read from a booted `run_server`; no covering test: `cluster_status_lists_both_reconcilers.rs` hand-builds `AppState`, so it does not assert the booted registry); CLI-S (`cluster status` typed output from a scripted `/v1/cluster/info` body); DROP only `dispatched >= 1` (D2) | control-plane `/v1/cluster/info` | CP guest; CLI-S host_pure | S2 |
| same: `node_list_against_in_process_server_returns_boot_time_row_with_no_nodes_diagnostic_message` (152) | CLI-S (`empty_state_message` contains "self-register", not "phase-1-first-workload", from a scripted one-row answer as the boot writes it (node `local`, region `local`); the constant is `overdrive-cli/src/commands/node.rs:60`); asserts the CLI maps that one row (`output.rows == [scripted row]`); D1 reversed in the slice 02 review, see below | CLI | host_pure | S2 |
| same: `cluster_status_with_no_server_returns_transport_error` (185) | CLI-S (unreachable endpoint in the trust triple, no server) | CLI | host_pure | S2 |
| `deploy.rs`: `submit_with_valid_toml_against_in_process_server_returns_submit_output_with_intent_key_and_next_command` (127) | CLI-S (`next_command`, `output.endpoint == config endpoint`, `intent_key` echo of the scripted body; `outcome == Inserted` and the scripted `spec_digest` mapped unchanged; the recorded request is one `POST /v1/workloads` whose body is the Job spec read from the TOML: id `payments`, replicas 3); the `spec_digest.len() == 64` check is dropped, the digest's shape is the control plane's (D7, narrowed in the slice 02 review) | CLI | host_pure | S2 |
| same: `submit_with_zero_replicas_returns_invalid_spec_before_any_http_call` (174), `submit_with_malformed_toml_syntax_returns_invalid_spec` (237), `submit_against_unreachable_endpoint_returns_transport_error_naming_endpoint_with_actionable_suggestions` (268), `submit_transport_error_display_does_not_contain_raw_reqwest_token` (327) | CLI-S (the scripted helper mints the trust triple; "before any HTTP call" asserts the helper saw zero requests) | CLI | host_pure | S2 |
| same: `submit_accepts_job_section_toml_and_persists_job_discriminator` (360) | CLI-S (the captured request is the Job variant of `SubmitSpecInput`); `outcome == Inserted` and the digest mapped unchanged (D8 reversed in the slice 02 review). The pinned name is kept; it overstates the test: that the Job discriminator is persisted is proven in `submit_round_trip.rs:231`, this test proves the CLI sends the Job variant | CLI | host_pure | S2 |
| `deploy_udp_walking_skeleton.rs`: `deploy_udp_service_is_accepted_and_persisted_intent_carries_proto_udp` (117) | split: CLI-S ("Accepted.", `workload_id == "dns-resolver"`); CP (persisted intent has exactly one UDP listener on 5353 and no TCP listener; `vip_allocator_lifecycle.rs:~371` covers the `alloc_status` projection, not the store read or the TCP-absence); `outcome == Inserted` and the digest mapped unchanged (D9 reversed in the slice 02 review) | CLI render; control-plane submit plus store | CLI-S host_pure; CP guest | S2 |
| `endpoint_from_config.rs`: `job_submit_reads_endpoint_from_config_when_no_override_is_provided` (94) | CLI-S (the scripted server was hit; `output.endpoint` equals the config endpoint); `outcome == Inserted` and the digest mapped unchanged (D10 narrowed in the slice 02 review: `workload_id` stays dropped) | CLI `ApiClient::from_config` | host_pure | S2 |
| `http_client.rs`: `from_config_loads_trust_triple_and_builds_client` (105) | CLI-S (https `base_url`, pinned CA completes a handshake against a scripted TLS server); DROP `node_list` `rows.len() == 1` (D3) | CLI | host_pure | S2 |
| same: `node_list_against_in_process_server_returns_ok` (157) | DROP whole test (D4) | n/a | n/a | S2 |
| same: `submit_job_then_describe_round_trips_via_http_client` (179) | CLI-S (the client encodes `SubmitWorkloadRequest` and decodes `WorkloadDescription` over scripted bodies); DROP `Inserted`, digest, describe spec, digest equality (D5) | CLI | host_pure | S2 |
| same: `cluster_status_with_no_server_returns_transport_error_with_actionable_message` (243), `from_config_with_malformed_base64_ca_returns_config_load_error` (348), `stringify_reqwest_error_reports_tls_handshake_distinctly_from_tcp_refused` (417) | CLI-S (the third serves with CA#1 and writes a trust triple naming CA#2, both from `mint_ephemeral_ca`) | CLI | host_pure | S2 |
| same: `submit_with_invalid_spec_returns_http_status_400_with_error_body` (291) | CLI-S (scripted 400 with `field=replicas` maps to `CliError::HttpStatus`); DROP the server body assertions (D6) | CLI | host_pure | S2 |
| `service_submit_streaming_cli_dispatch.rs`: `cli_submit_streaming_service_routes_to_service_submit_event_consumer` (104) | CLI-S (scripted NDJSON of `ServiceSubmitEvent` Accepted then Stable; asserts the Service summary rendered and no "Job '"; no tolerated-error branch, AC2.5) | CLI | host_pure | S2 |
| `submit_jq_pipeline.rs`: `pipe_redirected_submit_emits_64_char_hex_spec_digest_via_json_lane` (107) | CLI-S (`should_stream(false,false)` false; scripted JSON ack with a fixed 64-hex digest is emitted lowercase); DROP `Inserted` (D11) | CLI | host_pure | S2 |

### Slice 03: server contracts without a guest

| Source | Destination | Owners and evidence | Placement | Sn |
|---|---|---|---|---|
| `operator_tunnel_refusals.rs`: `an_unknown_service_is_refused_naming_it_and_listing_the_declared_services` (138), `a_job_is_refused_because_tunnels_need_a_vm_service` (158), `a_service_with_no_running_instance_is_refused_naming_the_restart_verb` (179), `a_request_that_is_not_an_http1_upgrade_is_refused_before_selection` (213) | CP (status, `error`, message, `field`; a plain reqwest GET with the upgrade headers, no tunnel client, the client built from the trust triple with the CA pinned (`add_root_certificate` plus the operator identity) and never `danger_accept_invalid_certs`, the same trust posture as `PublicApi::from_trust_config`; the unknown-service 404 and the upgrade guard have no covering test, `tunnel_refusals.rs:64-128` (test) pins only the `TunnelRefusal` to status mapping) | control-plane `handlers::tunnel_workload` (`handlers.rs:2548`, `require_tunnel_upgrade` `:2625`) | CP guest (Sim dataplane, no VM driver) | S3 |
| same, CLI half | CLI-S: one scripted test: a scripted 404 or 409 refusal gives `CliError::Tunnel{Refused}` and an empty stdout (no test asserts empty stdout without a server: `tunnel_cli_surface.rs:110` renders only) | CLI `commands::tunnel` | host_pure | S3 |
| `serve_probe_refusal.rs`: `serve_refuses_to_start_when_cgroup_fs_probe_fails` (104) | CLI-U (OQ-7 pinned, below): `run_with_adapters` with `SimCgroupFs::inject_round_trip_mismatch`; asserts `CliError::ProbeRefused`, the `health.startup.refused` event (`reason = "cgroup_fs.probe"`), and that the adapters builder is never called. The empty-`data_dir` check is carried (slice 03 review F2: the refused boot leaves `data_dir` empty); D31 to D33 record the three assertions the Sim seam cannot carry | CLI composition root `serve.rs:261-272`; port `traits/cgroup_fs.rs`, `SimCgroupFs` | crate default host_pure | S3 |
| `volume_boot_probe.rs`: `sad_a_broken_volume_pool_refuses_startup` (153), `a_node_with_no_labelled_partition_boots_and_logs_not_composed` (205), `guard_a_healthy_pool_boots_without_a_refusal_or_a_not_composed_event` (223) | CP (`ControlPlaneError::VolumeBackingBoot` Display carries "volume pool probe failed" plus the detail; events `volume_backing.probe` and `volume_backing.not_composed`; no covering test for the refusal or the event) | control-plane `probe_volume_backing` (`lib.rs:3829-3850`, events `:3842`, `:4263`), `error.rs:784` | CP guest | S3 |
| same: `a_deployed_volume_workload_launches_through_the_composed_volume_pool` (282) | CP (Sim VMM recording the attachment; `volumes_created() == 1`; the prefix `/dev/mapper/overdrive-ovd--` is asserted only in `launch_supersession.rs:948` (worker test), so it moves rather than drops) | control-plane `compose_vm_driver`, worker `VmDriver`, `SimVolumePoolProbe` | CP `kvm-tests` cfg, `guest = "cgroup-default", profile = "nested-launch"` (as source) | S3 |
| `walking_skeleton.rs`: `walking_skeleton_ws1_ws2_ws3_post_adr_0020_wire_shape` (145) | split: CLI-S (`intent_key`, describe `allocations_total == rows.len()`, `empty_state_message` rule; scripted bodies); DROP `replicas_running == 0` and "no allocation Running" (D29: a race-window state, see V7), digest and `Inserted` (165-188), describe digest (247), `Unchanged` resubmit (298-316), 409 (320-341), `cluster_status` reconcilers and broker fields (D12); no CP part remains for this test | CLI render | CLI-S host_pure | S3 |
| same: `describe_for_unknown_workload_returns_typed_http_status_404_with_actionable_message` (359) | CLI-S (scripted 404 maps to `CliError::HttpStatus{404}` with an actionable message); DROP the server body (D13) | CLI | host_pure | S3 |
| same: `config_file_remains_on_disk_after_serve_shutdown` (395) | CP (the operator trust triple written by `tls_bootstrap::write_trust_triple` still exists after `ServerHandle::shutdown`; `tls_bootstrap.rs:180,277` (test) cover the file shape, not persistence after shutdown) | control-plane `run_server` and `tls_bootstrap` | CP guest | S3 |
| `workload_restart.rs`: `workload_restart_for_declared_workload_returns_restart_output` (109), `workload_restart_of_stopped_workload_returns_resumed` (171), `workload_restart_for_unknown_workload_returns_typed_404_and_nonzero_exit` (225) | CLI-S (label preserved from a scripted `Restarted` or `Resumed`; `output.endpoint` equals config; scripted 404 gives `HttpStatus{404, not_found}` and a non-zero `cli_error_to_exit_code`); DROP the three server outcomes (D14) | CLI | host_pure | S3 |
| `nested_virtualization_restart.rs`: `a_restart_that_withdraws_the_declaration_stops_admitted_opted_in_workloads_launching` (206) | CP (boot with the node file declaring nesting, deploy, shutdown, withdraw, boot again over the same data dir; no `create` for the nested allocation; plain workload created and not Failed); DROP the rendered-wording line (D22) | control-plane admission, boot, scheduler; worker launch gate; `vm_driver_start_failure_contract.rs:1146-1193` (test) covers the gate alone, not the restart composition | CP `kvm-tests`, `profile = "nested-launch"` (as source) | S3 |
| `guest_activation_bound.rs` (off-list): `a_node_shutdown_during_a_hung_guest_activation_completes_cleanly` (108), `a_stop_during_a_hung_guest_activation_takes_effect_before_the_deadline` (131) | CP (shares the CP-local `boot`/`deploy_job`/`recording_vmm`/`vm_job` module with the test above; moves in the same slice) | control-plane shutdown and stop; worker activation | CP `kvm-tests`, `nested-launch` (as source) | S3 |
| `nested_virtualization_admission.rs` (off-list): `sad_an_opted_in_job_is_refused_on_a_node_that_does_not_declare_nesting` (143), `sad_an_opted_in_service_is_refused_on_a_node_that_does_not_declare_nesting` (162), `sad_an_explicit_false_declaration_refuses_like_an_absent_one` (192), `plain_vms_are_unaffected_on_a_node_that_does_not_declare_nesting` (208), `an_opted_in_workload_is_admitted_on_a_node_that_declares_nesting` (242) | CP (409 `nested_virtualization_not_offered`, field `vm.nested_virtualization`, message naming `[node] nested_virtualization`, asserted on the HTTP status and typed body; the helper `assert_unknown` becomes a `GET` of the describe route answering 404 for the refused id; no intent key written; no VIP allocated by the refusal, the VIP read from the describe body; plain and opted-in admission). The CLI-side shape the source asserted, `CliError::HttpStatus { status, body }`, is the status-to-error mapping already pinned by the CLI-S 400 and 409 mapping tests (`http_client.rs:291` and `route_withdraw_error_mapping.rs:120`), so no CLI assertion is carried. No covering test: the error code appears only in `error.rs` and this file | control-plane admission (`error.rs`), `load_node_config` | CP guest | S3 |
| `node_configuration.rs`: `the_node_id_and_region_in_the_file_are_the_booted_nodes` (84), `without_a_node_id_in_the_file_the_nodes_id_is_local` (98), `the_vsock_ports_in_the_file_are_the_ports_the_node_bound` (190), `a_deployed_workloads_allocation_is_placed_on_the_nodes_configured_id` (239) | CP (boot through the pub `load_node_config` then `run_server`; the node row, `handle.vsock_ports()` and alloc `node_id == edge-1` through HTTPS). No covering test boots with a configured id, region or vsock ports (`node_health_writer_runs_at_boot.rs:120-186` (test) asserts the defaults; `serve_kernel_assigned_vsock_ports.rs:59` (test) kernel-assigned only) | control-plane `node_config.rs:43`, `run_server`, scheduler | CP guest | S3 |
| same: `sad_a_reserved_vsock_port_refuses_boot_naming_the_section_and_key` (114), `sad_an_invalid_node_id_refuses_boot_naming_the_section_and_key` (135), `sad_an_incomplete_dataplane_section_refuses_boot_naming_the_section` (153), `sad_a_missing_node_file_refuses_boot_naming_the_path` (167) | CLI-U (OQ-7 pinned: the CLI-owned parts are the `CliError::NodeConfiguration` Display (`http_client.rs:163-196`), the mapping `serve.rs:254-256`, and the ordering "refused before probe, store or bind" `serve.rs:215-256`; assertions: Display text, builder not called, trust triple not written). The loader's own refusal text stays covered by `node_config_loader.rs:153,176,214,240` (test) and is not dropped from there | CLI composition root; loader owned by control plane (`node_config.rs:43`) | crate default host_pure; the node-file write is to a process-private tempdir, so the module is `#[cfg(test)]` only and runs in the default lane beside the probe module | S3 |

### Slice 04: gateway Route surface (9 tests, not 8)

| Source (`public_ingress_gateway.rs`) | Destination | Owners and evidence | Placement | Sn |
|---|---|---|---|---|
| `route_deploy_on_a_gateway_disabled_node_is_rejected_before_the_spec_is_parsed` (187) | split: CLI-S (scripted 409 maps to `HttpStatus` in both stream modes); CONF (POST of a valid and an unparsable Route on a gateway-disabled node: 409 `gateway_disabled`, "public ingress gateway is disabled", no field, no route or gateway intent key; the DELETE variant is `route_withdrawal.rs:107` (test), the POST ordering is not covered) | control-plane route handler plus gateway disable gate; `RouteNode::boot_without_gateway` | CLI-S host_pure; CONF `guest = "cgroup-default"` (existing route files' placement) | S4 |
| `route_withdraw_on_a_gateway_disabled_node_is_rejected_before_the_id_is_parsed` (241) | CONF (invalid id on a disabled node answers `gateway_disabled`, never 400, no intent keys); DROP the CLI 409 mapping (D18) | as above | CONF | S4 |
| `route_deploy_is_one_shot_with_the_same_outcome_in_both_stream_modes` (430) | CLI-S (both stream modes return `DeployResourceOutput::Route`, elapsed < 10 s, same id and generation, from scripted answers); DROP `Declared`/`Unchanged`/`Replaced` outcomes (D15) | CLI | host_pure | S4 |
| `route_deploy_operator_text_is_the_pinned_three_lines_in_both_stream_modes` (507) | CLI-S (`render::route_deploy_accepted` text exactly three lines) | CLI render | host_pure | S4 |
| `a_route_document_that_is_not_exactly_one_route_table_is_rejected_and_deploys_nothing` (566) | CLI-S (`InvalidSpec` for `[route]` plus `[job]`, an unknown field and a TOML syntax error in both modes; "deploys nothing" is re-expressed as: the scripted server received zero requests, the CLI-boundary observable of the same fact; the store key count is a server artifact of it) | CLI | host_pure | S4 |
| `the_operator_client_declares_conflicts_and_rejects_withdraws_and_reads_status` (645) | split: CLI-S (`ApiClient::submit_route`, `withdraw_route`, `gateway_status` map 201, 409, 400, 200 from scripted bodies); CONF (POST with an invalid id answers 400 `validation` naming `id`; `route_withdrawal.rs:123` (test) covers DELETE only); CP (`GET /v1/gateway/status` projects `enabled` and `configured_address 127.172.0.1:443`; uncovered); DROP declare 201, 409 naming both ids, `Withdrawn`/`Unchanged` (D16) | control-plane gateway status handler; gateway | as listed | S4 |
| `a_status_point_read_failure_is_a_redacted_500_and_the_next_read_recovers` (702) | split: CLI-S (scripted 500 maps to `HttpStatus`); CP (the 500's wire body is the fixed `gateway_status_read` answer with no field and no cause text, key file name or key material, and the next read recovers after the fault is lifted, via the CP-owned `IssueFaultStore`); nothing dropped (D17 reversed at the slice 04 review) | control-plane status handler | CLI-S host_pure; CP guest | S4 |
| `a_gateway_whose_issuance_keeps_failing_reports_the_count_and_cause_on_the_status_body` (869), `a_disabled_node_answers_the_fixed_body_without_reading_a_stale_row` (912) | CP (the `/v1/gateway/status` wire projection and the disabled fixed body; no covering test; owner rows are tested at `overdrive-gateway/tests/integration/public_ingress_gateway.rs:2512`) | control-plane status handler | CP guest | S4 |

### Slice 05: VM run and stop (promotes the VM helpers before 15 leaves)

| Source | Destination | Owners and evidence | Placement | Sn |
|---|---|---|---|---|
| `vm_stop_restart_and_vmm_death.rs` (15 tests): `guest_exit_without_agent_report_is_unreported_crash_never_completed` (873), `host_killed_hypervisor_is_a_crash_treated_like_a_crashed_process` (984), `agent_reported_exit_zero_reaches_the_completed_terminal` (1110), `operator_stop_is_terminated_and_consumes_no_restart_budget` (1171), `stopping_a_vm_reaches_the_operator_stop_terminal_like_a_process` (1283), `unresponsive_guest_is_stopped_within_bounded_grace_never_a_crash` (1393), `restarted_vm_boots_from_a_clean_unmodified_rootfs_copy` (1535), `guest_supervisor_reaps_its_command_group_and_preserves_direct_child_status` (2819), `guest_control_stream_errors_keep_bounded_teardown_and_original_error` (3072) | CONF `vm_stop_restart_and_vmm_death.rs` (the in-file `GuestControlVmm`, `GuestControlBeacon`, `GuestControlScript`, `LifecycleTraceLayer` move with them; the doubles are injected through `NodeAdapters.vm.vmm`/`.beacon`, pub fields) | worker `classify_vm_exit` (`vm_driver.rs:2544`), `run_exit_watcher` (`:2657`), `VmDriver::stop` (`:2111`); control-plane `exit_observer`; reconciler `WorkloadLifecycle`; guest `overdrive-init` | profile `nested-launch-rustc` | S5 |
| same: `hypervisor_runs_bounded_nonroot_and_landlock_confined` (1814), `confinement_ruleset_follows_declared_rootfs_path_not_a_hardcoded_dir` (1883), `vm_landlock_rules_are_exactly_the_exclusive_run_dir_write` (1959), `confined_deploy_leaves_operator_kernel_and_rootfs_mode_and_bytes_unchanged` (2060) | HOST `vmm_launch_in_scope.rs` neighbours: drive `CloudHypervisorVmm` through the `Vmm` port with `VmFixture`, read `/proc` through the promoted `vmm_process` readers. Single owner: the launch confinement is `build_confined_command` (`overdrive-host/src/vmm.rs:268`, UidDrop `:345`, `:480-495`). The three Landlock tests overlap each other and are kept (no covering test is named, policy (b)) | host launcher | HOST `kvm-tests`, profile as `vsock_vmm_device.rs:701` | S5 |
| same: `host_that_cannot_confine_refuses_the_workload_and_never_starts_unconfined` (2183) | CP (`SimVmm` injects `ConfinementUnavailable(Landlock)`; row is `Failed` with `VmConfinementUnavailable{Landlock}`, never Running, not `DriverInternalError`; the path is `VmDriver::start` to the CP action shim and reconciler; the test body never boots a hypervisor, its own doc says so) | worker `classify_vmm_error`, control-plane shim | CP guest | S5 |
| same: `confinement_adds_no_new_operator_surface` (2306) | split: CLI-S (the rendered `workload_describe` of a constructed Terminated snapshot contains none of landlock, seccomp, confinement, uid-drop, uid_drop; no covering test); DROP the completion assertion (D25) | CLI render | host_pure | S5 |
| `vm_walking_skeleton.rs` (14 tests): `vm_workload_runs_to_completion_and_exit_code_reaches_operator` (781), `vm_non_zero_guest_exit_code_is_reported_not_the_hypervisors` (830), `vm_guest_that_never_starts_is_never_reported_running` (888), `vm_platform_contains_the_hypervisor_it_started` (1031), `vm_deadline_arm_leaks_nothing` (1565), `vm_guest_exit_report_is_never_overwritten_by_vmm_teardown_exit` (1676), `vm_registry_reports_vm_supported_when_cloud_hypervisor_present_and_healthy` (1744), `vm_that_exceeds_declared_memory_is_diagnosed_as_oom_not_bare_signal_9` (2143), `two_vm_jobs_on_one_serve_each_boot_from_the_rootfs_their_own_spec_named` (2337) | CONF `vm_walking_skeleton.rs` (the mTLS-composed variants run on the guest world's real dataplane; the Sim-dataplane variants keep real dataplane too, see V8) | worker `vm_driver.rs:2630` (OOM via `memory.events`), host cgroup scopes, reconciler, control-plane `compose_vm_driver` | `nested-launch-rustc` | S5 |
| same: `vm_workload_deploys_through_the_same_verb_as_a_process_workload` (948) | CLI-S (a `[vm]` TOML produces a Job request with the VM driver arm; the CLI conversion is the CLI-owned fact); DROP `Inserted` and `workload_id` (D27) | CLI TOML parser | host_pure | S5 |
| same: `every_cloud_hypervisor_thread_carries_the_launch_filter_under_its_own_filters` (1358) | HOST (reads `Seccomp` mode 2 per VMM thread at READY and after a vsock round trip; owner `launch_seccomp` in the host launcher). `libc`, `nix`, `rustix` are already regular dependencies of `overdrive-host` (V7 of the investigation), so no Cargo change | host launcher | HOST `kvm-tests` | S5 |
| same: `vm_absent_boots_node_with_no_vm_entry_and_classifies_deploy_naming_capability` (1836), `vm_capability_flag_probe_failure_injected_via_vmm_override_refuses_boot` (1955), `vm_non_reflink_staging_directory_refuses_boot_via_executed_ficlone` (2008) | CP (compose and refusal are control-plane: `compose_vm_driver` `lib.rs:3872`, registry-miss `action_shim/mod.rs:2413,3015`; the first needs `#[serial(env)]` for the `PATH` edit, per-test guest isolation applies in CONF but CP uses `serial_test`, a CP dev-dependency; the third uses the real `CloudHypervisorVmm::with_image_dir(/dev/shm)` so its executed FICLONE probe `probe_reflink` `vmm.rs:882` refuses boot). The wording "VM driver probe refused" and "Landlock" is asserted on the typed `ControlPlaneError` Display; DISTILL verifies the CLI wrapper adds no wording, else a CLI-S render assertion carries it | control-plane composition, host probe | CP guest; the third `kvm-tests` | S5 |

### Slice 06: VM reclaim

| Source | Destination | Owners and evidence | Placement | Sn |
|---|---|---|---|---|
| `vm_reclamation_tier3.rs` (11): `vm_survivor_with_no_vm_registry_entry_is_reclaimed_via_observed_empty` (650), `restart_under_the_production_composition_reclaims_a_surviving_vm_before_serving` (719), `steady_state_sweep_reclaims_a_stranded_scope_without_restarting_serve` (796), `steady_state_sweep_kills_a_surviving_vmm_at_a_later_tick` (889), `restart_orphan_terminal_row_is_byte_unchanged_after_reclamation` (958), `failed_stop_orphan_terminal_row_is_byte_unchanged_after_reclamation` (1054), `reclaiming_an_svid_holding_allocation_submits_the_fourth_evaluation` (1231), `reclaim_then_fresh_start_retains_predecessor_and_resets_history` (1364), `guest_self_exit_without_stop_leaves_no_rootfs_clone_in_operator_dir` (1547), `hypervisor_death_without_stop_leaves_no_rootfs_clone_in_operator_dir` (1627), `serve_restart_losing_in_memory_rootfs_plan_leaves_no_rootfs_clone` (1714) | CONF `vm_reclamation.rs` (all 11; the unclean shutdown is `GuestWorld::kill`, the reboot `GuestWorld::reboot`; rows are read with `PublicApi::alloc_status`) | reconciler `VmReclamation` (`vm_reclamation.rs:207`, sweep 30 s `:237`), control-plane boot drive (`vm_reclamation_boot.rs:80`), shim (`action_shim/reclamation.rs:215,247,283`), worker `VmDriver::stop` (`vm_driver.rs:2111`), host `kill_scope` (`vm_host_state.rs:223`) | `nested-launch-rustc` | S6 |

### Slice 07: VM boot, sizing, volumes

| Source | Destination | Owners and evidence | Placement | Sn |
|---|---|---|---|---|
| `vm_boot_failure_vocabulary.rs`: `missing_configured_rootfs_is_named_precisely_and_leaks_no_vm_resources` (584), `kernel_deleted_after_composition_is_named_precisely_and_spawns_no_hypervisor` (706), `hypervisor_removed_after_composition_names_every_searched_path` (818), `guest_that_never_beacons_reports_the_boot_deadline_and_console_tail` (948), `guest_that_dies_before_beaconing_reports_the_hypervisor_exit_and_console_tail` (1085), `kernel_replaced_with_an_incompatible_image_reads_as_a_format_problem` (1200), `job_plus_vm_spec_is_accepted_and_its_allocation_reaches_running` (1728), `unservable_rootfs_directory_names_the_directory_and_the_clone_requirement` (2426) | CONF `vm_boot_failure_vocabulary.rs` (typed reason in the row, plus the residue check `assert_no_allocation_scoped_vm_residue`; the render halves leave, see the CLI-S row) | worker `VmDriver::start` classification (`vm_driver.rs:1867`), host `CloudHypervisorVmm::create` (UidDrop `vmm.rs:480-495`), control-plane shim | `nested-launch-rustc` | S7 |
| same: `unmapped_start_failure_reads_as_unclassified_and_preserves_its_verbatim_cause` (1481), `absent_vm_capability_names_what_is_missing_not_an_internal_platform_error` (2164) | CP (`SimVmm.inject_persistent_create_failure` needs no hypervisor; the second is composition: `driver.vm.not_composed`, `PATH` hides the hypervisor, `#[serial(env)]`) | worker `VmDriver::start`, control-plane `lib.rs:3607-3639` | CP guest | S7 |
| same: `scheduled_vm_workload_reaches_running_when_its_first_firing_becomes_due` (1931, RED scaffold) | CONF `vm_boot_failure_vocabulary.rs`, keeps `#[should_panic(expected = "RED scaffold")]` and `#[overdrive_test(guest = "cgroup-default")]` + `#[test]` unchanged (AC4.4) | schedule and VM start | as source | S7 |
| same, render halves (10 tests use `render::workload_describe`) | CLI-S: one table-driven pure test `workload_describe_names_each_vm_boot_failure_cause` over constructed snapshots for `VmRootfsNotFound`, `VmHypervisorAbsent`, `VmBootDeadlineExceeded`, `VmGuestExitUnreported`, `VmKernelFormatUnsupported`, `VmConfinementUnavailable { control: UidDrop }` (the eighth cause, asserted by `unservable_rootfs_directory_names_the_directory_and_the_clone_requirement` at `:2481`; its label reads `VM confinement control uid_drop unavailable: {detail}`), and the two `DriverInternalError` renders: the unclassified start failure with its verbatim cause (`unmapped_start_failure_...`, `:1393`) and the absent VM capability (`absent_vm_capability_...`, `:2231`) (the vocabulary test's helper `assert_named_cause_is_rendered` `:398` is the oracle: the render contains `reason.human_readable()` and the verbatim detail not already containing it); DROP the `VmKernelNotFound` case (D21). No render test covers these eight today | CLI render; core `transition_reason.rs:958` | host_pure (acceptance, pure) | S7 |
| `vm_resources_sizing.rs`: `declared_cpu_2000_yields_two_guest_online_cpus` (365), `sub_core_cpu_250_yields_one_guest_online_cpu_and_reaches_running` (411), `declared_memory_2gib_is_guest_observed_and_reported_by_describe` (491), `declared_cpu_and_memory_match_guest_observed_on_single_private_backing` (615) | CONF `vm_resources_sizing.rs` (the `Memory:` render line at `:548-570` is dropped, D26; `row.resources.memory` remains asserted) | core `vcpus_for` (`vm/config.rs:385`), worker `VmDriver::start` (`vm_driver.rs:1645`), host launch | `nested-launch-rustc` | S7 |
| `volume_survives.rs` (9): `data_written_by_the_guest_survives_a_workload_restart` (473), `a_record_the_guest_flushed_survives_a_killed_vmm` (534), `an_operator_stop_keeps_the_volume_and_a_resume_reattaches_it` (554), `a_replacement_waits_for_the_claim_while_the_old_writers_io_drains` (592), `a_failed_host_flush_reaches_the_guests_fsync_as_an_error` (683), `a_workload_stop_during_a_held_claim_returns_promptly_with_no_failed_row` (819), `a_node_boots_past_a_vm_stuck_in_exit_left_over_by_a_serve_crash` (947), `a_workload_stop_during_guest_boot_terminates_the_vmm_and_keeps_the_volume` (1064), `a_claim_taken_after_the_claim_wait_fails_the_launch_as_a_held_volume` (1262) | CONF `volume_survives.rs` (the real volume pool comes from `NodeAdapters::host`; `kill_serve_owner` becomes `GuestWorld::kill`; the volume-line render at `:512` is dropped, D23) | host volume pool (`volume_backing.rs`), worker claim wait (`vm_driver.rs:159-182`), control-plane probe, reconcilers | `profile = "volume-pool"` | S7 |

### Slice 08: vsock and guest stack

| Source | Destination | Owners and evidence | Placement | Sn |
|---|---|---|---|---|
| `vsock_fault_matrix.rs` (5): `the_serve_owners_death_resets_every_far_end_and_the_next_boot_reclaims_the_vm` (172), `a_guest_reset_ends_the_vmm_and_resets_every_far_end` (232), `a_killed_vmm_resets_the_far_end_of_its_flow` (273), `a_far_reader_that_stops_blocks_the_sender_and_the_flow_resumes_in_order` (315), `closed_udp_sockets_release_their_slots_before_and_after_pairing` (364) | CONF `vsock_fault_matrix.rs` (the 1,100-socket UDP churn and the 10 s plateau stay: single deterministic cases, user ruling OQ-5) | guest flow owner (`guest_network/flow_owner.rs:371`), `overdrive-fwd/src/lib.rs:86`, worker `vm_driver.rs:1188`, host `vmm.rs:152`, kernel vhost-vsock | `nested` | S8 |
| `vsock_density.rs` (2): `every_vm_at_density_round_trips_through_its_own_attachment` (192), `serve_down_at_density_is_fail_closed_and_the_next_boot_reclaims_every_vm` (269) | CONF `vsock_density.rs` at 3 VMs (unique `workload_addr`, unique CIDs, each tag served once from `node_side_addr`, serve-down dial refused and no host-socket reach before and after `kill`, reboot reclaims and re-places the CID set); names kept (SC1); the 64-VM point leaves for the benchmark (OQ-5 below) | as 17 plus nft and routes | `nested` (not `nested-cohort`) | S8 |
| `vsock_walking_skeleton.rs`: `a_vm_workload_round_trips_tcp_and_udp_through_serve_and_deploy` (54) | CONF `vsock_walking_skeleton.rs` (whole; `assert_exact_operator_stopped_service_lifecycle_delta` moves with `guest_stack_mtls_egress` into the conformance helper module) | as 17 plus certificate and probe owners | `nested` | S8 |
| `guest_stack_mtls_egress.rs`: `the_same_guest_reaches_a_non_mesh_destination_in_the_clear` (1743), `operator_exit_78_after_ready_is_an_ordinary_result` (2542) | CONF `guest_stack_mtls_egress.rs` | worker, host, store-local, control-plane; `NetNs`, `TestCidrLease` | `nested-launch-rustc` | S8 |
| same: `early_observation_failure_awaits_every_cleanup_owner_before_reporting` (2459) | stays, as a pure harness test: it proves that the harness helper `finish_after_authoritative_cleanup` reports an observation failure only after the stop and the capture have finished, which is a property of test support, not of a product owner. The body keeps its assertion and its 60 s bound and replaces the server boot, the VM and `WireCapture::start` with scripted cleanup futures (no server, no guest, no AF_PACKET socket). Name kept. It lives in the same `#[cfg(test)]` module as the helper (`tests/conformance/src/guest_stack.rs`), `host_pure` by the lib's default | none (test support) | `placement!(host_pure)` via the lib default | S8 |
| same: `the_operator_sees_the_microvm_workloads_own_mesh_address_not_its_transit_hop` (1843) | split: CONF (the snapshot equals the independently reconstructed pre-change snapshot plus one `workload_addr`); DROP the frozen-render comparison (D24) | control-plane describe, worker | `nested-launch-rustc` | S8 |
| same: DROP `synthetic_d7_accounting_rejects_competing_capture_counts` (1933, whole test, D28); `tcp_offload_ambiguity_is_scoped_to_eligible_ipv4_tcp_frames` (1981), `peer_wire_reassembly_uses_sequence_space_and_deduplicates_loopback_copies` (2093), `peer_wire_reassembly_rejects_gaps_conflicts_and_unknown_copy_directions` (2338), `every_d7_decoder_and_oracle_error_fails_closed` (2375, proptest, case count unchanged) | conformance `src/wire_capture.rs` `#[cfg(test)]` module (moved with the decoder; no production owner exists, the types are defined in this file only). `proptest` is added to the conformance dev-dependencies if absent (already a workspace dependency). D28 drops the tautological first test | none | `host_pure` via `overdrive_test_default!(host_pure)` in `tests/conformance/src/lib.rs` | S8 |
| `serve_lifetime_fail_stop.rs`: `a_shared_network_fail_stop_wins_over_a_ready_interrupt_and_exits_status_one` (633), `a_shared_network_fail_stop_shutdown_is_abandoned_when_the_ten_second_bound_elapses` (724), `a_repaired_shared_network_loss_never_ends_serve` (821) | split. CP `shared_network_fail_stop_real_nft.rs` (control-plane suite, which already depends on `overdrive-netlink`; conformance gains no netlink dependency): the server halves, driven by `run_server` over the host dataplane and `ServerHandle::shutdown_requested()` (`lib.rs:3080`) with the real nft fault (`overdrive_netlink::nft::{observe_shared_ip_intercept, replace_shared_ip_intercept_atomically, delete_table}`): the typed request `RecoveryDeadlineExceeded` plus `IpRules` appears within the deadline; a repaired loss leaves `shutdown_requested` pending, emits `UNHEALTHY` then `RESTORED`, no `SUPERVISOR_FAIL_STOP`, and the program returns to the pre-fault identity. The Sim-driven sibling is `shared_guest_network_fail_stop_recovery.rs:187` (test) and asserts `FlowListeners`, not `IpRules`. CLI halves (precedence, the 10 s bound and `Drained`/`Abandoned` classification, exit code 1, no sleep armed on a graceful stop): CLI-U in `serve_lifetime.rs`, driven through the Gap 1 resolution | control-plane supervisor (`lib.rs:1819`), host netlink | CP `guest = "cgroup-default"` | S8 |
| same: `an_operator_interrupt_stops_a_healthy_serve_with_status_zero` (583) | CLI-U only (its assertions are wholly CLI-owned: `ServeExit::Stopped{Interrupt}`, `exit_code() == 0`, no clock sleep armed; graceful server shutdown is already covered by the control-plane `server_lifecycle.rs`); driven through the Gap 1 resolution (`ServeLifetime::run_with` over doubles; no server) | CLI `serve_lifetime.rs:259-265` | crate default host_pure | S8 |

### Slice 09: operator tunnel and fixture retirement

| Source | Destination | Owners and evidence | Placement | Sn |
|---|---|---|---|---|
| `operator_tunnel_routing.rs` (6): `a_tunnel_after_a_restart_lands_on_the_new_instance` (62), `alloc_pins_one_instance_and_a_replaced_or_unknown_pin_is_refused` (113), `an_undeclared_port_is_refused_naming_the_declared_ports_and_nothing_is_dialled` (164), `a_stopped_service_is_refused_naming_the_restart_verb` (194), `a_running_guest_that_accepts_nothing_is_reported_as_refused_by_the_guest` (224), `the_six_failure_classes_print_six_distinct_messages` (248) | CONF `operator_tunnel_routing.rs` through the raw `UpgradeClient`; the last keeps the five refusal bodies and the mid-session stop ending `AllocationEnded`; DROP its CLI-text half (D20) | control-plane tunnel route, restart, guest | `nested` | S9 |
| `operator_tunnel_session.rs` (7): `an_operator_reaches_a_vm_service_listener_and_the_node_gains_no_listener` (51), `bulk_transfers_in_both_directions_at_once_are_byte_exact` (92), `stdin_end_of_input_half_closes_and_completes_a_guest_side_consumer` (156), `a_stdin_that_cannot_drain_does_not_stall_stdout` (201), `a_stdout_that_is_not_read_does_not_stall_stdin` (257), `two_concurrent_sessions_to_one_service_do_not_interfere` (296), `a_vanished_operator_releases_the_session_and_a_new_tunnel_starts_fresh` (347) | CONF `operator_tunnel_session.rs` through `UpgradeClient` (16 MiB each way stays). The raw client sends explicit `HALF_CLOSE`; the CLI's own stdin-to-frame translation is no longer exercised, see Addition A2 | tunnel conductor, guest-flow owner, host dataplane | `nested` | S9 |
| `operator_tunnel_teardown.rs` (6): `stopping_the_service_ends_an_open_tunnel_with_the_allocation_ended_cause_within_the_bound` (49), `shutting_down_serve_ends_an_open_tunnel_with_the_serve_shutdown_cause` (128), `shutting_down_serve_with_a_stalled_operator_drops_the_connection_and_reports_connection_lost` (160), `a_guest_that_closes_first_is_not_reported_as_a_platform_fault` (204), `a_guest_kernel_crash_ends_the_tunnel_with_the_guest_reset_cause` (232), `nothing_is_left_after_an_ending_and_a_new_tunnel_works_after_restart` (264) | CONF `operator_tunnel_teardown.rs` (1 GiB stream stays); DROP the pinned `AllocationEnded` text (D19); the stalled-operator test splits: CONF asserts EOF with no `END` frame and shutdown returns, CLI-S asserts the scripted upgrade-then-drop gives `CliError::Tunnel{ConnectionLost}` (needs the scripted upgrade route, Addition A1) | server shutdown, supervisor, VMM kill, vhost-vsock | `nested` | S9 |
| `serve_fixture.rs` (9), `vsock_support.rs` (18), `operator_tunnel_support.rs` (28), `serve_lifetime_support.rs` (off-list, not on the allowlist), `fixtures/standin_hypervisor.rs` (moved in S1) | DEL with the last importer: `vsock_support` and `operator_tunnel_support` after slice 09's three files, `serve_fixture` last, `serve_lifetime_support` in S8 in the commit that moves `serve_lifetime_fail_stop.rs` (its last importer, once `kill_serve_owner` and `Lane::kill_serve` are gone). The earlier S8 commit that adds `run_with` deletes `ServeSignal::Kill`, `ServeExit::Killed` and `ServeHandle::kill_for_test` from `overdrive-cli/src` (Gap 1 resolution) | n/a | n/a | S9 |
| Slice 09 carries, in the same slice and before the deletion of files 27 and 29: the scripted upgrade route (A1) and the two CLI pump tests (A2), so the CLI's stdin-to-frame translation and the `ConnectionLost` mapping are never untested at any commit | CLI-S | `ConnectionLost` mapping (A1); stdin end-of-input sent as `HALF_CLOSE`, independent stdin and stdout pumps (A2) | host_pure | S9 |

### Slice 10: close-out (Addition A7)

| Source | Destination | Owners and evidence | Placement | Sn |
|---|---|---|---|---|
| `workload_describe.rs` (27 tests, outside the 174 baseline) | stay in `overdrive-cli/tests/integration/workload_describe.rs`; each `#[overdrive_test(guest = "cgroup-default")]` becomes `#[overdrive_test(host_pure)]` | CLI `render::workload_describe`, `commands::workload::describe` against an in-file loopback TLS stub; no server, kernel or KVM read | host_pure | S10 |
| `guest_end_observed_real_vmm.rs` + `facts.rs` (1 test: the end read of `VmDriver` over a real hypervisor with the exit gate closed, outside the 174 baseline) | `crates/overdrive-control-plane/tests/integration/guest_end_observed_real_vmm.rs` + `guest_end_observed_real_vmm/facts.rs`, name kept; gate `integration-tests` + `kvm-tests` (both already declared by `overdrive-control-plane`; no Cargo change) | worker `VmDriver`, host `CloudHypervisorVmm`, control-plane `cgroup_manager::create_and_enrol_control_plane_slice_at` | `guest = "cgroup-default", profile = "nested-launch"` unchanged | S10 |

### Destination counts

Destination parts per target (a split test counts once per part; DISTILL pins the `nextest list` baseline of 174 source tests, so these counts carry a margin of the splits DISTILL refines).

| Target | Parts | By slice |
|---|---|---|
| `tests/conformance` guest-placed | about 92 | S1 7, S4 3, S5 18, S6 11, S7 22, S8 12, S9 19 |
| `tests/conformance` lib unit lane (`host_pure`: 4 decoder tests, `early_observation_failure_awaits_every_cleanup_owner_before_reporting`) | 5 | S8 5 |
| `overdrive-control-plane` integration | about 37 | S2 3, S3 22, S4 4, S5 4, S7 2, S8 2 (real-nft fail-stop) |
| `overdrive-host` integration | 5 | S5 5 |
| `overdrive-cli` scripted or pure render (CLI-S) | 38 (+2 with Addition A2) | S2 22, S3 6, S4 6, S5 2, S7 1, S9 1 (+2 A2) |
| `overdrive-cli` in-crate (CLI-U) | 8 | S3 5, S8 3 |
| benchmark function | 1 | S8 (replaces the 64-VM point) |
| dropped whole test | 2 | S2 (`http_client.rs:157`, D4), S8 (`synthetic_d7_accounting_rejects_competing_capture_counts`, D28) |
| No `overdrive-worker` destination: it has no `kvm-tests` and no test needed one | 0 | |

Source tests per slice: S1 7, S2 23, S3 31 (24 on the list plus 7 off-list), S4 9, S5 29, S6 11, S7 24, S8 21, S9 19. Total 174.

## Wave: DESIGN / [REF] Test-support surface and Cargo changes

The test-support items and their homes are the Reuse Analysis rows above; DISTILL shapes their bodies. Public shapes pinned: the `UpgradeClient`/`TunnelSession` surface (Reuse row), `GuestWorld::{boot, kill, reboot, shutdown}` plus the `assert_kvm_substrate()` contract, `PublicApi::{alloc_status, restart_workload}`. Everything else is DISTILL's.

Cargo and configuration changes (each listed, none made):

| File | Change | Why |
|---|---|---|
| `tests/conformance/Cargo.toml` | add `libc.workspace = true` (`overdrive-netlink` and `rtnetlink` are added at the slice 08 review for the uplink and non-mesh endpoint fixtures, which `tests/conformance/CLAUDE.md` requires to be typed; the real-nft fail-stop test still lives in the control-plane suite); add `proptest` as a dev-dependency if absent; add to the `nix` features only those not unified from the workspace entry (`socket`, `net`, `sched` are enabled workspace-wide, `signal` already here); add `x509-parser` if the moved `V6SpiffeVerifier` needs it. No `kvm-tests` feature, no `serial_test`, no `overdrive-cli` (AC1.4) | AF_PACKET constants, remote identity |
| `crates/overdrive-testing/` | new module `vmm_process`; extension of `vm_fixture`. No new dependency (`libc`, `tokio`, `sha2` present) | OQ-3 promotions that have two or more consumers (`TeardownBound` and `wire_capture` are not promoted) |
| `crates/overdrive-control-plane/Cargo.toml` | none: `kvm-tests`, `overdrive-testing`, `serial_test`, `reqwest`, `overdrive-netlink` (regular) are present | |
| `crates/overdrive-host/Cargo.toml` | none: `libc`, `nix`, `rustix` are regular dependencies; `kvm-tests` and `overdrive-testing` present | |
| `crates/overdrive-cli/Cargo.toml` | slice 10 prunes dev-dependencies and the `kvm-tests = []` feature that no CLI test uses any longer (deletion discipline, DELIVER decides each by compile) | |
| `crates/overdrive-bench-families/` | `src/families/vsock_density.rs`, one `pub mod` line in `src/lib.rs`, a `benchmarks/catalogue.md` row | OQ-5 |
| `.config/nextest.toml` | (a) delete the CLI module filters that name moved files (`:539`, `:553`, `:607`, `:631`, `:647`, `:679`, `:858`, `:862`, `:902`) with their slices; (b) no package-wide `host-kernel-shared` entry for `overdrive-system-conformance`, so the existing per-binary conformance entries (`:882`, `:893-894`, `:915`, `:951`) keep running beside the new binaries in parallel. A guest-placed body runs in a fresh guest, which is the isolation boundary for node-global kernel state (`testing.md` § "Test placement": "the guest is the isolation boundary"), so the new guest-placed conformance and control-plane binaries get no `host-kernel-shared` entry. A per-binary `host-kernel-shared` entry is added only for a new binary whose bodies touch host-global kernel state outside a guest; none is planned. Each new conformance binary whose longest bound exceeds the default slow-timeout gets a per-binary `slow-timeout` entry derived from its stated bounds (as `:893-895` does); (c) delete the CLI catch-all `package(overdrive-cli) & binary(integration)` (`:729`) in slice 10 when no CLI test touches node-global state. The five filters that already match nothing (`:286`, `:564`, `:572`, `:585`, `:662`) predate this feature and are not touched | the catch-all at `:729` is why a file leaving the CLI silently leaves `host-kernel-shared`; the destination relies on the guest, not on the group |
| `crates/overdrive-cli/tests/{acceptance,integration}.rs` | module declarations follow the moves; both `#[path]`-include `common/scripted_control_plane.rs` | mechanical |

## Wave: DESIGN / [REF] OQ-7: the CLI-owned `serve` logic

Read: `serve.rs`, `serve_lifetime.rs`, `node_config.rs`, the three test files and their helpers.

| Item | Owner of the asserted behaviour | Verdict |
|---|---|---|
| `serve_probe_refusal` | CLI composition root: `cgroup_fs.probe()`, the `health.startup.refused` event and `CliError::ProbeRefused` are `serve.rs:261-272`; the control plane is not involved | **PINNED.** `run_with_adapters` (`pub`) with `ServeArgs { node_config: None, .. }` (all fields pub; `load_node_config(None, ..)` returns before any I/O, `node_config.rs:47`) and `SimCgroupFs::inject_round_trip_mismatch()` (`overdrive-sim/src/adapters/cgroup_fs.rs:229`) refuses before the adapters builder runs and before any server starts. It cannot be a file under `crates/overdrive-cli/tests/` because the lint matches the token `run_with_adapters` anywhere in code; it is a `#[cfg(test)]` unit test in `serve.rs` (existing lane, existing `overdrive-sim` dev-dependency, crate default placement). No production change |
| `node_configuration` | the loader is control-plane owned (`node_config.rs:43`) and already tested (`node_config_loader.rs`); the boot facts (id, region, vsock ports, placement) are control-plane `run_server`; the CLI owns the `NodeConfigError` to `CliError::NodeConfiguration` mapping and Display (`serve.rs:254-256`, `http_client.rs:163-196`) and the order "refused before probe, store, bind" (`serve.rs:215-256`) | **PINNED**: 4 boot-fact tests to CP, 4 refusal tests to CLI-U (table above). Amends DISCUSS AC3.2, see Changed Assumptions |
| `serve_lifetime_fail_stop` | `ServeLifetime::run` is concrete over `ServeHandle`, whose only field wraps the concrete `ServerHandle`; neither has a public constructor except through `run_with_adapters` / `run_server`; no trait exists. Precedence, the 10 s `FAIL_STOP_OUTER_BOUND`, `Drained`/`Abandoned` classification and the no-sleep-armed property (`serve_lifetime.rs:210-272`) cannot be driven by a scripted handle with today's API. `ServeExit::exit_code()` and `FAIL_STOP_OUTER_BOUND` are testable now but cover none of the four behaviours | **PINNED** by the Gap 1 resolution below: `ServeLifetime::run` delegates to a private `run_with` parameterised over the handle's two operations, so the four CLI-owned behaviours are CLI-U tests over doubles. The server halves of tests 2 to 4 go to the control-plane suite (real-nft fail-stop) |

## Wave: DESIGN / [REF] OQ-4: duplicate-assertion drop list (policy (b); the record)

Each assertion is dropped only where the named test asserts the same observable. Control-plane paths are under `crates/overdrive-control-plane/tests/`.

| # | Dropped assertion (file::test:line) | Covered by |
|---|---|---|
| D1 | REVERSED (slice 02 review F1): the CLI-S test scripts the boot-time row and asserts `rows` equals it, so the test's name is true. Formerly: `cluster_and_node_commands.rs::node_list_against_in_process_server_...:152` `rows.len() == 1` | `integration/node_health_writer_runs_at_boot.rs:44,:120`; `integration/observation_empty_rows.rs:142` |
| D2 | `cluster_and_node_commands.rs::cluster_status_against_in_process_server_...:106` `dispatched >= 1` only (the `noop-heartbeat` registry assertion moves to the CP part of the split, because `cluster_status_lists_both_reconcilers.rs` hand-builds `AppState`) | `integration/workload_lifecycle/convergence_loop_spawned_in_production_boot.rs:218,:245` |
| D3 | `http_client.rs::from_config_loads_trust_triple_and_builds_client:129` `rows.len() == 1` | as D1 |
| D4 | `http_client.rs::node_list_against_in_process_server_returns_ok:157` (whole test) | as D1 |
| D5 | `http_client.rs::submit_job_then_describe_round_trips_via_http_client:179` `Inserted`, digest, describe spec, digest equality | `integration/submit_round_trip.rs:181`; `integration/describe_round_trip.rs:148,:348` |
| D6 | `http_client.rs::submit_with_invalid_spec_returns_http_status_400_with_error_body:291` server body (`error`, `field=replicas`, message) | `integration/submit_round_trip.rs:280` (error, message); `acceptance/error_mapping_exhaustive.rs:41` (field `replicas`) |
| D7 | NARROWED (slice 02 review F2): `Inserted` is asserted again as the CLI's mapping of the scripted acknowledgement; only digest length 64 stays dropped. `deploy.rs::submit_with_valid_toml_...:127` `Inserted`, digest length 64 | `integration/submit_round_trip.rs:181`; `acceptance/submit_job_idempotency.rs:288` |
| D8 | REVERSED (F2): `Inserted` and the digest are asserted as mapped from the scripted acknowledgement. `deploy.rs::submit_accepts_job_section_toml_...:360` `Inserted` | as D7; persisted Job: `submit_round_trip.rs:231` |
| D9 | REVERSED (F2), as D8. `deploy_udp_walking_skeleton.rs::...:117` `Inserted` | as D7 |
| D10 | NARROWED (F2): `Inserted` and the digest are asserted as mapped; `workload_id` stays dropped. `endpoint_from_config.rs::...:94` `workload_id`, `Inserted`, digest | as D7 |
| D11 | REVERSED (F2); the 64-char and lowercase-hex checks of the scripted digest are deleted (a scripted digest cannot fail them), replaced by the passthrough check. `submit_jq_pipeline.rs::...:107` `Inserted` | as D7 |
| D12 | `walking_skeleton.rs::walking_skeleton_ws1_ws2_ws3_...:145`: digest and `Inserted` (165-188), describe digest (247), `Unchanged` resubmit (298-316), 409 (320-341), `cluster_status` reconcilers and broker fields | the CP part of the `cluster_and_node_commands` split (registry, broker); `submit_round_trip.rs:181`; `describe_round_trip.rs:348`; `integration/idempotent_resubmit.rs:187`, `acceptance/submit_job_idempotency.rs:150`; `idempotent_resubmit.rs:274,:458`, `submit_job_idempotency.rs:216`; D2's tests |
| D13 | `walking_skeleton.rs::describe_for_unknown_workload_...:359` server 404 body | `integration/describe_round_trip.rs:260` |
| D14 | `workload_restart.rs::...:109,:171,:225` server `Restarted`, `Resumed`, 404 | `acceptance/restart_workload_outcome.rs:156,:134`; `acceptance/restart_workload_unknown.rs:86`; the real stop writing the sentinel: `acceptance/job_stop_intent_key.rs` |
| D15 | `public_ingress_gateway.rs::route_deploy_is_one_shot_...:430` `Declared`, `Unchanged`, `Replaced` | `tests/conformance/tests/route_reference_admission.rs:210`; `crates/overdrive-gateway/tests/integration/public_ingress_gateway.rs:1307` |
| D16 | `public_ingress_gateway.rs::the_operator_client_declares_...:645` declare 201, 409 naming both ids, `Withdrawn`/`Unchanged` | `route_reference_admission.rs:210,:354`; `tests/conformance/tests/route_withdrawal.rs:39,:66,:83` |
| D17 | REVERSED (slice 04 review F3); nothing is dropped. The source's redacted-500 body assertions are restored in the CP test `gateway_status_wire::a_status_point_read_failure_is_a_redacted_500_and_the_next_read_recovers`, on the real `run_server` wire body for all three fault cases (`error == "gateway_status_read"`, the fixed message, `field == None`, none of the fault marker, the key and certificate file names, `PRIVATE KEY`, `BEGIN CERTIFICATE`, `ciphertext`, `intent.redb`). The unit test `acceptance/gateway_status_read_error_mapping.rs:39,:50,:61` still covers the error-to-body mapping; the CP test covers the wire | `acceptance/gateway_status_read_error_mapping.rs:39,:50,:61` (mapping) |
| D18 | `public_ingress_gateway.rs::route_withdraw_on_a_gateway_disabled_node_...:241` CLI 409 mapping | `crates/overdrive-cli/tests/integration/route_withdraw_error_mapping.rs:120` |
| D19 | `operator_tunnel_teardown.rs::stopping_the_service_...:97` `AllocationEnded` text | `crates/overdrive-cli/tests/acceptance/tunnel_cli_surface.rs:84` |
| D20 | `operator_tunnel_routing.rs::the_six_failure_classes_...:305` CLI ending texts pairwise distinct | `tunnel_cli_surface.rs:135` |
| D21 | `vm_boot_failure_vocabulary.rs::kernel_deleted_after_composition_...:773-778` render of `VmKernelNotFound` | `acceptance/render_workload_describe.rs::render_workload_describe_renders_job_kind_aware_view_on_live_path:778` |
| D22 | `nested_virtualization_restart.rs::...:295-299` rendered "does not declare it ([node] nested_virtualization)" | `crates/overdrive-core/tests/acceptance/driver_start_failure.rs:221-228` (wording) with D21's test (render embeds `human_readable()`) |
| D23 | `volume_survives.rs::data_written_by_the_guest_survives_a_workload_restart:512` volume line in describe | `acceptance/workload_describe_volume.rs::describe_shows_the_volume_size_and_guest_serial:40` |
| D24 | `guest_stack_mtls_egress.rs::the_operator_sees_the_microvm_workloads_own_mesh_address_...:1905-1925` frozen render | `acceptance/render_workload_describe.rs::render_workload_describe_surfaces_the_persisted_canonical_address:470` |
| D25 | `vm_stop_restart_and_vmm_death.rs::confinement_adds_no_new_operator_surface:2306` the exit-0 completion | `vm_stop_restart_and_vmm_death.rs::agent_reported_exit_zero_reaches_the_completed_terminal:1110` (moves to CONF unchanged) |
| D26 | `vm_resources_sizing.rs::declared_memory_2gib_...:548-570` `Memory:` render line | the goldens `ND295_SERVICE_GOLDEN` and `ND295_JOB_GOLDEN` (`Memory: 1KiB`) at `acceptance/render_workload_describe.rs:1276,:1305`. **Conditional**: DISTILL names the golden-asserting test fns from `nextest list`; if none asserts the `Memory:` line the assertion is kept as one line of a CLI-S render test, not dropped |
| D27 | `vm_walking_skeleton.rs::vm_workload_deploys_through_the_same_verb_as_a_process_workload:948` `Inserted`, `workload_id` | as D7; the VM admission path is `vm_boot_failure_vocabulary.rs::job_plus_vm_spec_is_accepted_and_its_allocation_reaches_running:1728` (moves to CONF) |
| D28 | `guest_stack_mtls_egress.rs::synthetic_d7_accounting_rejects_competing_capture_counts:1933` (whole test) | no covering test is needed: it sums a hard-coded array (`[40, 60, 50]`) and asserts 3, 150 and `3 + 1 != 3`, none of which calls the decoder or the oracle, so no change to production or test-support code can fail it. The decoder's accounting is exercised by the four decoder tests that move and by the proptest `every_d7_decoder_and_oracle_error_fails_closed` |
| D29 | `walking_skeleton.rs::walking_skeleton_ws1_ws2_ws3_...:207-226` no allocation Running and `replicas_running == 0` right after submit | `integration/describe_round_trip.rs` (describe snapshot rows and counts). Premise traced (`development.md` § "Ground the premise"): the source's own comment (`:200-205`) says the assertion holds because the node "composes no VM driver", and that the convergence loop wakes on submit and may already have written a row, so it is a race-window assertion about a state the system converges away from (`development.md` § "A convergent record cannot answer ..." symptoms); a production `serve` composes the workload's driver and the allocation reaches Running. The only deterministic producer is the CLI fixture's composition (Sim dataplane, no VM driver for the kind), a test seam. `allocations_total == rows.len()` and the `empty_state_message` rule stay in the CLI-S part |
| D30 | `serve_lifetime_fail_stop.rs::a_repaired_shared_network_loss_never_ends_serve:821` the CLI-owned verdicts (after a repaired loss the lifetime owner keeps serving and ends only on the operator interrupt, with status 0). The server halves stay in the control-plane real-nft test | CLI-U `serve_lifetime.rs::an_operator_interrupt_stops_a_healthy_serve_with_status_zero`, which the acceptance designer strengthens to wait first, so the interrupt is delivered only after the lifetime owner is parked on its select |
| D31 | `serve_probe_refusal.rs::serve_refuses_to_start_when_cgroup_fs_probe_fails` the probe failure is a real `RealCgroupFs` `NotADirectory` substrate error from a probe root under a regular file (slice 03 review F2) | not reachable in the CLI-U seam: the default lane has no real filesystem, so the CLI-U test refuses through `SimCgroupFs::inject_round_trip_mismatch`. The real adapter's substrate failure is asserted by `crates/overdrive-worker/tests/integration/real_cgroup_fs/probe_with_custom_root.rs::with_probe_root_scopes_away_from_real_cgroupfs` (a real `RealCgroupFs` probing a non-cgroupfs root returns `ProbeError::Substrate`; the error kind there is `ENOENT`, not `NotADirectory`, and that test does not assert the kind), and the refusal's mapping of any `ProbeError` to `CliError::ProbeRefused` plus the `health.startup.refused` event is the CLI-U test's own assertion |
| D32 | same source: the probe root under the regular file never came into existence (`!probe_root.exists()`) | no covering test is needed: `SimCgroupFs` has no probe root on a filesystem, so the observable does not exist in the CLI-U seam, and the real adapter's probe-root handling is `probe_with_custom_root.rs` above |
| D33 | same source (comment on the builder): "binding nothing: no trust triple written under the operator config dir" | no covering test is needed: DISTILL ruled it vacuous. The only path from `run_with_adapters` to a trust triple is the adapters builder followed by `run_server`; the CLI-U test asserts the builder never ran, and (restored, slice 03 review F2) that `data_dir` stays empty, so a trust-triple check could not fail independently. The trust triple's own persistence is `trust_triple_survives_shutdown` |
| D34 | `guest_stack_mtls_egress.rs::early_observation_failure_awaits_every_cleanup_owner_before_reporting` (baseline row 150) the ordering of the harness helper `finish_after_authoritative_cleanup` over scripted cleanup futures | tautology ruling: the helper had no caller outside its own test (the moved guest-stack tests tear down through `GuestWorld::tear_down` / `Drop`, which do not use it), so the test proved only its own scripted closures. The helper and its test are deleted together. The real teardown ordering is `GuestWorld::tear_down` (server shutdown, then the host-state restoration wait), asserted by every guest test that ends in `tear_down` |

List size: 34 entries (3 whole tests, 31 assertion groups; D26 conditional). D31 to D33 were added at the slice 03 review (2026-12-29), pre-approved by the user for a stated reason. D34 was added at the slice 08 review (2026-12-30), approved by the user.

Near-duplicates deliberately **not** dropped (no strictly covering test, policy (b)): `stopping_a_vm_reaches_the_operator_stop_terminal_like_a_process` against `operator_stop_is_terminated_and_consumes_no_restart_budget`; `vm_registry_reports_vm_supported_...` against `vm_workload_runs_to_completion_...`; the three Landlock tests against each other; `operator_tunnel_refusals.rs:179` against `operator_tunnel_routing.rs:194`. Whether to merge any of them is the user's call, not proposed here.

## Wave: DESIGN / [REF] OQ-5: `vsock_density` split

- **Conformance case:** `vsock_density.rs` keeps its two test fns at 3 VMs (the smallest count that distinguishes "unique" from "a pair"): unique per-VM `workload_addr`, unique CIDs, each flow served once from `node_side_addr`, serve-down dial refused with no host-socket reach before and after `kill`, reboot reclaims every VM and re-places the CID set. `ATTACHMENTS = 64` and the 600 s bounds go.
- **Benchmark family `vsock-density` (new, user-ruled; approved with Addition A5 as narrowed here):** file `crates/overdrive-bench-families/src/families/vsock_density.rs`, modelled on `families/vm_lifecycle.rs`: `#[overdrive_bench(family = "vsock-density", substrate = native, arms = ["attachments"], replicates = 12, ...)]` on one `fn vsock_density_attachments(rep: &mut Replicate) -> Result<(), ReplicateFailure>`; exactly one profile, `attachments-64` (the 3-VM point is the conformance case, so no second count is measured; the `vm-lifecycle` family's `healthy-concurrency-4` is the precedent for a concurrent VM profile); `smoke(guest = "cgroup-default", profile = "nested-cohort")` (the guest profile sized for the 64 x 128 MiB cohort) generates the one-replicate-per-arm nextest smoke test; one metric: `first_deploy_to_last_round_trip_ns`, the wall time from the start of the first deploy call to the remote peer's observation of the last round trip (the window covers the whole cohort, because VMs boot while the sequential deploy loop runs; a non-positive interval is a `ReplicateFailure`, never a zero sample). The count of distinct attachments is not a metric: a replicate whose peer-served tag set is not exactly `tag(0..64)` over both TCP and UDP returns a `ReplicateFailure` (recorded and counted per `benchmarks/methodology.md`, never zero-filled). _Slice 08 review revised the metric window and the smoke profile (from "last deploy return to last Terminated row" and `nested`); both are within the approved A5 decision (one profile, one wall-time metric in ns, the attachment count as a failure condition)._
- **Time bound (derived, not measured).** Per-replicate timeout 600 s, the bound the source test already carries; `replicates = 12`: `benchmarks/methodology.md` refuses fewer than 9 `ok` replicates per arm, and 12 leaves room for up to 3 failed replicates, where the `vm-lifecycle` family's 30 buys a tail estimate this family does not claim (one wall-time metric, no percentile claim). Worst case under the bound: 12 x 600 s = 2 h of exclusive admission; the expected figure is well below it and the first recorded run replaces the bound with its measured time in the catalogue row. The generated smoke test runs one `attachments-64` replicate once in a nested guest, bounded by the same 600 s; a smoke run that cannot fit the nextest budget is a DELIVER finding to surface to the user, not something to cut here.
- **Substrate and run.** Substrate is `native`: `benchmarks/catalogue.md` states that a family that launches VMs stays native and that nested VM-launch benchmarks are not offered. Run with `cargo xtask metal run --benchmark vsock-density` (exclusive admission by construction); one benchmark per family (`registry.rs::select`); results under `benchmarks/results/vsock-density/<run-id>/`; a catalogue row in `benchmarks/catalogue.md` with the five columns. Not a gate: no baseline or promotion policy is proposed (`testing.md` requires an approved one before any gate).
- **Not in the benchmark:** the correctness assertions at 64 (unique addresses at 64, fail-closed at 64) are replaced by the 3-VM conformance case; this is the user's ruling (OQ-5 (a)), recorded so the loss of the 64-point oracle is visible.

## Wave: DESIGN / [REF] OQ-8: end shape of the lint

In `xtask/src/placement_lint.rs`:

| Deleted | Where |
|---|---|
| `const CLI_SERVER_BOOT_ALLOWLIST` with its 36 entries and doc | `:161-210` |
| the `stale-cli-server-boot-allowlist` rule: both emit sites and strings | `scan_cli_sources` `:313-317` and `:320-327` |
| the `allowlist` parameter of `scan_cli_sources`, `scan` in tests, and the `listed` binding | `:300-312` |
| tests `an_allowlisted_file_that_starts_the_server_passes` (`:432`), `an_allowlisted_file_that_no_longer_starts_the_server_is_stale` (`:438`), `an_allowlisted_file_that_is_gone_is_stale` (`:446`), const `LISTED` (`:361`) | tests |
| module doc bullet for `stale-cli-server-boot-allowlist` | `:25-26` |

Kept: `CLI_TESTS_DIR`, `CLI_SERVER_BOOT_REMEDY` (cites `testing.md`, no #428), `starts_server`, `tokenize`, `helper_module`, `server_starters`, `read_rust_sources`, `scan_cli_tests`, finding `cli-test-starts-server`, and the tests `a_file_that_starts_the_server_is_reported_with_the_rule_and_remedy`, `every_server_boot_surface_is_detected`, `a_scripted_control_plane_comments_strings_and_a_module_declaration_pass`, `a_tls_stacks_own_server_config_is_not_the_servers` (they already pass `&[]`; drop the argument).

Rewritten (they used the allowlist as a prop): `a_file_that_reaches_the_boot_through_a_support_module_is_reported` (`:398`) now asserts both the support module and its user are reported (two findings); `a_module_named_like_a_test_but_not_a_support_module_is_not_a_boot_surface` (`:409`) now asserts that only the file that boots is reported and `UNLISTED` is not.

Guard: `the_workspace_cli_tests_hold_to_the_rule` stays, calls `scan_cli_sources(&sources)` and asserts the findings are empty; with no allowlist it reads "no file under `crates/overdrive-cli/tests` starts the server", and is the standing guard. Per OQ-6 (a) the lint does not learn to follow cross-module reach; the two off-list files are moved by slice 03, not detected.

## Wave: DESIGN / [REF] Guidance edits (exact text; nothing describes a transition afterwards)

1. `crates/overdrive-cli/CLAUDE.md` § "Test scope" (`:39-42`): replace "Existing test files here that start the server are legacy being moved out under [#428](https://github.com/overdrive-sh/overdrive/issues/428); do not copy them." with: "`cargo xtask placement-lint` rejects a file under `tests/` that starts the server (`cli-test-starts-server`). A refusal that `serve` makes before it starts the server (cgroup probe, node file) is tested in a `#[cfg(test)]` module of `src/commands/serve.rs`, which calls `run_with_adapters` and starts nothing."
2. `crates/overdrive-cli/CLAUDE.md` § "Endpoint resolution" → "Tests" (`:27-31`): replace "(the `tests/integration/workload_delete_stream_end.rs` pattern)" with "(the shared helper `tests/common/scripted_control_plane.rs`, which scripts JSON status answers, NDJSON streams, a trust triple minted from a second CA, and an HTTP/1 upgrade answer)".
3. `.claude/rules/testing.md` `:47-54`: replace "(the `workload_delete_stream_end.rs` pattern)" with "(the shared helper `tests/common/scripted_control_plane.rs`)", and replace the last two lines "The CLI test files that still start the server are legacy being moved out under [#428](https://github.com/overdrive-sh/overdrive/issues/428); do not copy them." with "`cargo xtask placement-lint` rejects a test file under `crates/overdrive-cli/tests/` that starts the server."
4. `.claude/rules/testing.md` `:2131-2134`: replace "that boots the server in-process (`cli-test-starts-server <path>`), and a file on its GH #428 allowlist that no longer does (`stale-cli-server-boot-allowlist <path>`). A listing" with "that boots the server in-process (`cli-test-starts-server <path>`). A listing".
5. `xtask/src/placement_lint.rs`: module doc `:22-26` keeps only the `cli-test-starts-server` bullet; the `:161-170` and `:171`, `:192-193` comments, the `:298-299` doc ("and an `allowlist` entry that no longer starts it") and the strings `:316`, `:324` are deleted with the code they describe.
6. `tests/conformance/CLAUDE.md` § "Reusable harness": add one bullet: "A crashed server is `ServerHandle::kill_for_test` (feature `integration-tests`) followed by constructing the exported handler again over the retained data directory; a graceful restart is `shutdown` followed by the same."
7. After slice 09, `grep -rnE '#428|issues/428' crates/overdrive-cli xtask/src/placement_lint.rs .claude/rules` returns no match (AC7.4). `docs/product/architecture/brief.md` is untouched: the test topology there does not change.

## Wave: DESIGN / [REF] Slice order against the importer graph

Confirmed: ten slices. Two amendments, one cut-line note, and the promotion steps the graph forces. Allowlist after each slice: 36 → 33 → 25 → 18 → 17 → 15 → 14 → 11 → 6 → 0 → 0.

| Slice | Files | Allowlist | Promotion or amendment it carries |
|---|---|---|---|
| 01 | 21, 23, **32** | 36→33 | build `GuestWorld` with `kill`/`reboot`/`PublicApi::alloc_status`/`restart_workload` (and re-point `RouteNode::restart`, the gateway world's `restart_workload` and `VmLifecycleWorld`'s status parsing to them); record the before and after Metal wall time of `overdrive-system-conformance` (validation budget); no `TeardownBound` promotion (file 21 drops its use). **File 32 pulled forward from slice 06**: R1 says slice 01 proves kill/reboot, but 21 and 23 never crash a server; file 32 is one test and the smallest consumer of both |
| 02 | 1-6, 11, 12 | 33→25 | land `common/scripted_control_plane.rs`; re-point the two existing scripted files and `service_kind_vm_workloads.rs` to it. Optional cut line: 02a = helper + 1, 3, 4, 5, 11, 12; 02b = 2, 6 |
| 03 | **7**, 10, 16, 19, 20, 24, 25 + `guest_activation_bound`, `nested_virtualization_admission` | 25→18 | **File 7 pulled forward from slice 09**: its tests are control-plane refusals needing no guest and no tunnel client. The pairs (25, nva) and (24, gab) leave together, the lint cannot see either import. Optional cut line: 03a = 10, 16, 24, 25, gab, nva; 03b = 7, 19, 20 |
| 04 | 8 | 18→17 | none |
| 05 | 14, 15 | 17→15 | **before file 15 leaves**: promote `stage_rootfs_with_extra_binary[ies]`, `build_*_binary`, `seal_packet_socket` to `vm_fixture` and the `/proc` readers plus `vsock_cid` to `vmm_process`; re-point `shared_staging_root` importers (`serve_lifetime_fail_stop`, `vsock_support`) to `default_staging_root()`; move the CLI-only TOML helpers still imported from file 15 (`write_toml`, `config_path`, `vm_job_toml`, `server_tmp_on_staging_root`, `poll_until_*`, and `TeardownBound`, which is not promoted) into `vsock_support.rs`, which already imports them and is deleted in slice 09. This breaks the `vm_walking_skeleton` <-> `vsock_support` cycle (`vsock_cid`, `config_path`, ...). `write_toml` is NOT promoted: the conformance and control-plane tests write a node file with `std::fs::write`, and the TOML builders die with their last CLI importer because conformance submits JSON through `PublicApi::submit_workload`. Optional cut line: file 14 then file 15 |
| 06 | 13 | 15→14 | none (kill/reboot proven in 01) |
| 07 | 31, 33, 34 | 14→11 | CLI-S render table |
| 08 | 17, 22, 30, 35, 36 | 11→6 | 22 and 36 leave together (36 imports 22's lifecycle-delta helper); `serve_lifetime_fail_stop` splits into the CP real-nft test and the CLI-U lifetime tests (the Gap 1 resolution lands in this slice, as a private `run_with` plus its `#[cfg(test)]` tests); the moves of files 17, 35 and 36 delete `kill_serve_owner` and `Lane::kill_serve` (their only callers leave); the `run_with` commit then deletes the rest of the `Kill` path (`ServeSignal::Kill`, `ServeExit::Killed`, `ServeHandle::kill_for_test`); `serve_lifetime_support.rs` is deleted in the last commit of the slice, the one that moves file 30, which imports it until then (32 left in slice 01, 34 in slice 07); benchmark family `vsock-density` |
| 09 | 26, 27, 29 + fixtures 18, 28, 9 | 6→0 | `UpgradeClient`; in this slice and before files 27 and 29 are deleted: the scripted upgrade route (A1) and the two CLI pump tests (A2), the CP-side tunnel-refusal tests having moved in slice 03. Smaller than planned because file 7 left |
| 10 | none on the allowlist; A7: `workload_describe.rs` (re-placed `host_pure` in the CLI) and `guest_end_observed_real_vmm.rs` + `facts.rs` (moved to `overdrive-control-plane`, `kvm-tests`) | 0→0 | delete the const and rule (OQ-8), guidance edits, nextest catch-all and dev-dependency pruning; the A7 re-placement and move land before the dev-dependency and `kvm-tests = []` pruning |

Dependencies that decide the order: `serve_fixture` (25 importers) leaves last; `vsock_support` (11 importers) after 21, 23 (S1), 17, 35, 36 (S8), 26, 27, 29, 28 (S9), `volume_survives` (S7) and `vm_walking_skeleton` (S5); `serve_lifetime_support` after 32 (S1), 34 (S7), 17 and 35 (S8, which drop `Lane::kill_serve`) and 30 (S8), so it leaves in S8 and `vsock_support` no longer imports it; `operator_tunnel_support` after 26, 27, 29. Each slice leaves the suite green because an importer may always leave before its exporter, and every exporter's still-imported helpers are promoted or relocated first (rows above). Slices 02, 03 and 05 stay at or over three days; the cut lines are by file.

## Wave: DESIGN / [REF] C4 Container: where tests live after the feature

```mermaid
C4Container
  title Test placement after cli-tests-own-cli-surface
  Person(dev, "Engineer or agent", "Adds or changes a test")
  System_Boundary(repo, "Overdrive workspace tests") {
    Container(clis, "CLI scripted tests", "Rust, host_pure", "Check args, rendering and error mapping against a scripted control plane")
    Container(cliu, "CLI in-crate tests", "Rust, cfg(test)", "Check serve refusals made before the server starts")
    Container(cp, "Control-plane tests", "Rust, tests/integration", "Check one-owner server contracts through the exported handler")
    Container(host, "Host tests", "Rust, kvm-tests", "Check launcher confinement of one VMM")
    Container(conf, "System conformance", "Rust, tests/conformance, guest placement", "Check contracts spanning owners with real guests")
    Container(testing, "Shared test support", "overdrive-testing", "Provides teardown bound, VM staging, process readers, packet decoder")
    Container(bench, "Benchmark families", "overdrive-bench-families", "Measure vsock density on native Metal")
    Container(lint, "placement-lint", "xtask", "Rejects a CLI test that starts the server")
  }
  System_Ext(server, "Exported server handler", "run_server and its public API")
  System_Ext(cli, "overdrive-cli handlers", "commands::*, render")
  Rel(dev, lint, "Runs before push")
  Rel(clis, cli, "Exercises")
  Rel(cliu, cli, "Exercises run_with_adapters of")
  Rel(cp, server, "Starts and calls")
  Rel(host, testing, "Reads process state through")
  Rel(conf, server, "Starts and calls over HTTPS")
  Rel(conf, testing, "Stages guests through")
  Rel(bench, server, "Starts and measures")
  Rel(lint, clis, "Scans sources of")
```

## Wave: DESIGN / [REF] Lifecycle Gate Ownership

Not applicable: no lifecycle gate is added, removed or moved. The feature relocates tests and deletes lint and guidance text; production behaviour, state meanings and ordering are unchanged (D1).

## Wave: DESIGN / [REF] Formal protocol model

Not applicable: no concurrent, ordered or crash-sensitive protocol is added or changed (D1); the moved tests' own protocols are specified by their existing owners.

## Wave: DESIGN / [REF] Validation items

No `Open` row is contract-shaping. Spike requests: none.

| ID | Item | Class | Status and evidence |
|---|---|---|---|
| V1 | A `tests/conformance` test can carry a guest placement and boot real guests | contract-shaping | **Settled by reading.** `vm_lifecycle_completion.rs:54` and three more files declare `#[overdrive_test(guest = "cgroup-default", profile = "nested-launch-rustc")]`; the body calls `VmLifecycleWorld::boot` (`vm_lifecycle.rs:141`), which runs `run_server` over `NodeAdapters::host`. `placement/groups.rs:55-60` lists `nested`, `nested-cohort`, `nested-launch`, `nested-launch-rustc`, `volume-pool` as profiles of `cgroup-default` for every package. Conformance needs no `kvm-tests` |
| V2 | Kill and reboot of the exported handler from conformance with no production API | contract-shaping | **Settled.** `ServerHandle::kill_for_test` is `pub` under `integration-tests`, which conformance forwards (`Cargo.toml` `[features]`); CP tests already crash and reboot over one data dir (`guest_attachment_pool_per_server.rs:219`, `server_lifecycle.rs:860`) |
| V3 | `run_with_adapters` refuses on a failed probe before the adapters builder runs and before any server starts | not contract-shaping | Settled by reading `serve.rs:245-272`; DISTILL proves RED then GREEN |
| V4 | `ServeLifetime` can be driven without a server | contract-shaping | **Settled by the Gap 1 resolution**: a private `run_with` over the handle's two operations; `serve_lifetime.rs:210-272` reads the handle only through `shutdown_requested()` and `shutdown()` |
| V5 | A reqwest `http1_only` client can take `resp.upgrade()` from conformance | not contract-shaping | The CLI does exactly this (`http_client.rs:301-328`) with the same workspace reqwest; conformance has reqwest. A failure changes the client's internals, not its pinned shape |
| V6 | The scripted helper can answer an HTTP/1 upgrade over rustls (101, then data or drop) | not contract-shaping | Not read; if axum-server cannot, the helper uses a raw tokio-rustls listener; the helper's capability (the pinned contract) is unchanged |
| V7 | `replicas_running == 0` right after submit (`walking_skeleton.rs:207-226`) is a production state | not contract-shaping | **Settled: not a production state** (`development.md` § "Ground the premise"): traced at `walking_skeleton.rs:200-226`. The assertion holds only in the window before the convergence loop's first row, on a fixture that composes no driver for the kind; production composes the driver and converges to Running, so the state is a race window plus a test composition. Dropped as D29; no CP test is written for it |
| V8 | Moving Sim-dataplane tests onto the guest world's real dataplane keeps them green | not contract-shaping | `vm_lifecycle_completion` already runs real dataplane in the guest; each moved test runs RED then GREEN on native Metal (SC6) |
| V9 | Whether the CLI wrapper adds wording around `ControlPlaneError` ("VM driver probe refused") | not contract-shaping | DISTILL reads `CliError`; if it adds text, one CLI-S render assertion carries it |
| V10 | The generated smoke replicate of the `vsock-density` family (64 VMs once, in a `nested-cohort` guest) fits the nextest budget | not contract-shaping | Bounded by the family's 600 s per-replicate timeout; measured at step 08-04: 40.2 s (see `deliver/validation-budget.md` V10) |

### Validation budget

- **Conformance suite growth.** About 92 guest-placed conformance test parts join `overdrive-system-conformance` (S1 7, S4 3, S5 18, S6 11, S7 22, S8 12, S9 19) plus 5 host_pure lib-unit tests; the CP suite gains about 37 parts, the host suite 5. Net guest boots across the repository fall from about 174 (source tests, each a fresh guest) to about 130: the CLI-S (38 plus 2), CLI-U (8), lib-unit (5) parts and the dropped tests no longer boot a guest. The moved tests keep their bounds, so total guest time falls with the boot count; DISTILL does not assume it.
- **Measurement that sets the budget.** Slice 01 records the Metal wall time of `cargo xtask metal run -- cargo nextest run -p overdrive-system-conformance --features integration-tests` before slice 01 and after it (same host, same commit otherwise) in the slice's evidence. Each later slice records the same figure; growth beyond what the boot-count arithmetic predicts, or a conformance run that no longer fits an ordinary Metal admission, is surfaced to the user rather than absorbed by a per-test timeout increase.
- **Hot paths.** None changed: the feature adds no production code path (the `run_with` of the Gap 1 resolution is called once per process lifetime).
- **Large tunnel streams (read, not assumed).** `operator_tunnel_teardown.rs` sends `BULK 1073741824\n` (a 12-byte command, `tunnel_peer::bulk`); the guest generates the stream, the operator reads 1 MiB, and the rest stalls at the 64 KiB pipe and socket buffers until the stop ends the tunnel, so the 1 GiB is a ceiling the test never reaches, not bytes moved. `operator_tunnel_session.rs` moves 16 MiB up and 16 MiB down (about 33 MiB, one SHA-256 over each, each side drained to completion), bounded by `IO_BOUND`. Both stay single deterministic cases (OQ-5).

## Wave: DESIGN / [REF] Changed Assumptions (DISCUSS contracts this design revises)

| DISCUSS statement | Revision | Reason |
|---|---|---|
| Slice 01 = files 21, 23; R1 mitigation "slice 01 proves kill/reboot and describe/restart/node" | Slice 01 also takes file 32; no node or cluster call exists in `PublicApi` (those server halves go to the control plane) | 21 and 23 never kill a server |
| Slice 09 holds file 7; file 7 candidate "CP (or CONF)" | File 7 → CP in slice 03 | no guest, no tunnel client needed |
| File 32 candidate "HOST (next to `vmm_launch_in_scope.rs`)" | CONF whole | `overdrive-host` has no control-plane dependency, so no serve or second boot |
| AC3.2 "the 8 `node_configuration` tests keep their names and assertions in the owning suite" | 4 boot-fact tests to CP, 4 refusal tests keep their names in `overdrive-cli/src` (CLI-U) | the refusal ordering and the Display text are CLI-owned; the loader refusal text stays in `node_config_loader.rs` |
| OQ-3 "tunnel client in `overdrive-testing`" | `tests/conformance/src/tunnel_client.rs` | `overdrive-testing` has no reqwest or hyper and no second consumer |
| OQ-3 "`write_toml`" promoted | not promoted | conformance submits JSON; node files are written with `std::fs::write` |
| Inventory: 8 gateway tests, 14 stop/restart tests | 9 and 15 | read |
| K3 baseline "33 CLI files with a guest placement" | K3 also counts the two off-list server-booting files and the two A7 files, and reads 0 at close-out | `workload_describe.rs` (27 render tests, re-placed `host_pure`) and `guest_end_observed_real_vmm.rs` (+`facts.rs`, moved to the control plane) start no server; both are in scope under Addition A7 |
| OQ-3 promotion list (`TeardownBound`, packet decoder to `overdrive-testing`) | neither is promoted: `TeardownBound` has no destination consumer (the guest is the isolation boundary); the decoder has one consumer file and stays in `tests/conformance/src` | the `overdrive-testing` promotion rule needs two consumers |
| AC5.4 "The five packet-decoder tests keep their assertions and their `proptest` case count" | four decoder tests keep them; `synthetic_d7_accounting_rejects_competing_capture_counts` is dropped (D28) | it asserts a hard-coded array against itself |
| US-CTO-5 / AC5.1: `serve_lifetime_fail_stop.rs` | the real-nft server halves go to the control-plane suite; the CLI-owned lifetime logic is tested in-crate over doubles | Gap 1 resolution; OQ-7 (a) |
| DoD 1 / SC1 for `walking_skeleton` | `replicas_running == 0` is dropped (D29) | not a production state |

## Wave: DESIGN / [REF] Additions for user approval

Approved by the user on 2026-12-28 (see "User approvals"), in the narrowed form below. Nothing here is created by DESIGN; DELIVER lands each in its slice.

- **A1. Upgrade route on the scripted control plane.** Failure prevented: the CLI's `ConnectionLost` mapping (a drop after `101` with no `END`) has no test once the teardown file leaves; `tunnel_cli_surface.rs:84` pins only its Display. Cost: one route in the helper (V6). Cheaper alternative: none that keeps the mapping tested. This extends OQ-2's helper beyond JSON, NDJSON and a second CA.
- **A2. Two CLI pump tests (new tests).** Failure prevented: a regression in the CLI's own stdin-to-frame translation (end of stdin sent as `HALF_CLOSE`; stdin and stdout pumps independent: `pump_stdin_to_connection` `commands/tunnel.rs:143`, `pump_connection_to_stdout` `:177`) goes undetected, because the only tests of it (`operator_tunnel_session.rs:156,:201,:257`) move to a raw client that bypasses it; `tunnel_cli_surface.rs` has no server-free coverage. Cost: two scripted tests on A1's upgrade route, default-lane runtime, no guest. Cheaper alternatives: one test only (half-close); or accept the loss, which `DoD` 1 forbids without your approval. Recommendation: both tests.
- **A3. Conformance Cargo additions** (the table above): `libc`, possibly `x509-parser`, `proptest` as a dev-dependency. `overdrive-netlink` is not added: the real-nft fail-stop test lives in the control-plane suite, which already depends on it, and no conformance consumer needs netlink. Failure prevented: none by itself; the consequence of moving the packet guards and the decoder tests.
- **A4. `.config/nextest.toml` edits** (table above): deletion of the CLI entries and per-binary `slow-timeout` entries where a new conformance binary's bounds exceed the default. No `host-kernel-shared` entry is added for guest-placed binaries, because the guest isolates node-global kernel state; the existing route and conformance binaries stay parallel. Failure prevented: a stale CLI entry silently grouping nothing.
- **A5. Benchmark family `vsock-density`** (OQ-5 ruling): one profile (`attachments-64`), one wall-time metric (ns), the distinct-attachment count as a replicate failure condition, 12 replicates, 600 s per-replicate timeout, no gate (see OQ-5). Failure prevented: none in correctness (the 3-VM case covers it); it preserves the 64-VM density point as a measurement. Cost: one family file, one catalogue row, native exclusive runs of at most 2 h under the bound. Alternative: a third profile on `vm-lifecycle` instead of a new family (reuse; changes that family's report).
- **A6. CLI in-crate tests** for `serve` refusals (probe, node file) and the serve-lifetime logic (Gap 1): new test modules in the existing default lane and crate-default placement, no new lane. Needs your nod because the same tests as files under `tests/` would be rejected by the lint.
- **A7. Two off-list files with guest placements are in scope (slice 10).** Neither starts a server, but both carry a guest placement, and leaving them would be an untracked scope limitation against K3. Failure prevented: a CLI test binary that still needs a guest or KVM after the migration, and a worker/host test of a real hypervisor sitting in the CLI crate.
  - `crates/overdrive-cli/tests/integration/workload_describe.rs`: its 27 tests call `render::workload_describe` over constructed `AllocStatusResponse` snapshots, or (module `capacity_wait_empty_state`) `describe` against an in-file loopback TLS stub that serves one canned answer. None boots a server (no `run_server`, `run_with_adapters` or `serve::run`), none reads kernel, cgroup or KVM state, and each binds at most one port-0 loopback socket and one tempdir. A guest placement is not needed. The 27 `#[overdrive_test(guest = "cgroup-default")]` declarations become `#[overdrive_test(host_pure)]` (declaration edits only; the file stays in `overdrive-cli`; a `placement!` on the file does not reach the nested module, so each declaration is edited). Contract shape: unchanged.
  - `guest_end_observed_real_vmm.rs` and `guest_end_observed_real_vmm/facts.rs` (1 test, `#[overdrive_test(guest = "cgroup-default", profile = "nested-launch")]`): builds `overdrive_worker::VmDriver` directly over the real `overdrive_host::CloudHypervisorVmm`, with `SimObservationStore`, and calls `overdrive_control_plane::cgroup_manager::create_and_enrol_control_plane_slice_at` for node setup. It imports nothing from `overdrive-cli` and starts no `serve`. **Owner: `overdrive-control-plane`**, `tests/integration/guest_end_observed_real_vmm.rs` (+ `guest_end_observed_real_vmm/facts.rs`). `overdrive-worker` cannot own it: it has no `kvm-tests` feature, and the node-setup helper lives in the control plane, which depends on the worker (a worker dev-dependency on the control plane would be a cycle). `overdrive-host` cannot own it: `VmDriver` is a worker type and the host crate has no worker dependency. The control plane already declares `kvm-tests = ["integration-tests"]` and depends on `overdrive-worker`, `overdrive-host`, `overdrive-sim` and `overdrive-testing` (dev). **Cargo feature: `kvm-tests` (with `integration-tests`), the gate the file already carries (`#![cfg(all(feature = "integration-tests", feature = "kvm-tests"))]`); no Cargo change.** The placement is unchanged. The lower-tier sibling stays in `overdrive-worker` (`acceptance::vm_driver_end_observed`).
  - Both are assigned to slice 10 (no importer, no dependency on any other slice; both left in the CLI crate would break K3 at close-out). The 28 tests are outside the 174 baseline of source tests in the 36 files plus the two off-list server-booting files; each is "moved under its name" or "re-placed in place", and DISTILL adds them to the accounting.

No deferral or scope limitation is introduced; no GitHub issue is proposed or created.

## Wave: DESIGN / [REF] Design gaps

**Gap 1 (approved 2026-12-28). The CLI-owned serve-lifetime logic is driven without a server by parameterising the lifetime owner over the handle's two operations.**
- Context: `ServeLifetime::run` (`overdrive-cli/src/commands/serve_lifetime.rs:210-272`) selects between the handle's `shutdown_requested()` and the signal stream with the request first, bounds a fail-stop shutdown with a 10 s injected-clock timer and classifies `Drained`/`Abandoned`; the CLI maps the result to exit 0 or 1.
- Problem: `run` takes the concrete `ServeHandle`, which wraps the concrete `ServerHandle`; neither has a public constructor except through a real boot and no trait exists. So precedence, the 10 s bound, exit-code mapping and "no sleep armed on a graceful stop" (the CLI-owned assertions of all four `serve_lifetime_fail_stop.rs` tests) cannot be asserted without booting a server, which the done condition forbids, or conformance, which cannot call CLI code.
- **Chosen: parameterise `run` over the two operations (option i).** `ServeLifetime::run(self, handle: ServeHandle)` keeps its signature and delegates to one private (non-`pub`) `async fn run_with` that takes the handle by value, an async operation `requested` borrowing it mutably (`ServeHandle::shutdown_requested`) and an async operation `shutdown` consuming it (`ServeHandle::shutdown`). The select and the `fail_stop` / `stop` bodies are unchanged and take the same two operations. Production passes the two `ServeHandle` methods and monomorphises to the code it has today. A `#[cfg(test)]` module in `serve_lifetime.rs` calls `run_with` over a plain test value and scripted operations, with `ServeSignals` and `Clock` doubles it already injects (`SimClock`, an existing `overdrive-sim` dev-dependency). Internal shape (async closures over a lending borrow, or a private generic inner function) is the crafter's call; the contract is: no public item changes, no `cfg` on production code, no new trait named in the crate's API.
- **Exact production-code delta.** (1) `serve_lifetime.rs`: add private `run_with`; `run` becomes a call to it; `fail_stop` and `stop` gain the `shutdown` operation parameter. (2) Deletion, per `development.md` § "Deletion discipline", in slice 08, in this order. First `serve_lifetime_support::kill_serve_owner` (line 132) and `Lane::kill_serve` (`vsock_support.rs:527-530`), once their callers (`vsock_fault_matrix.rs:182`, `vsock_density.rs:299`) have moved; `serve_lifetime_support.rs` stays, because `serve_lifetime_fail_stop.rs` still imports it. Then, in the same commit that adds `run_with`, so `stop` is parameterised over one shutdown operation only: `ServeSignal::Kill` and its `as_str` arm, `ServeExit::Killed` and its `exit_code` arm (137), the `Kill` arm of `stop` (`serve_lifetime.rs:266-270`) and `ServeHandle::kill_for_test` (`serve.rs:169-179`); this is safe because `kill_serve_owner` is already gone. Last, in the commit that moves `serve_lifetime_fail_stop.rs` (its only remaining importer), `serve_lifetime_support.rs` itself. Every other consumer has already left: `vm_crash_mid_launch.rs:205` in slice 01 and `volume_survives.rs:972` in slice 07. `OsServeSignals`, `FAIL_STOP_OUTER_BOUND` and every other public item are unchanged. `overdrive_control_plane::ServerHandle::kill_for_test` stays: conformance and control-plane tests call it.
- **Why this is not production shaped for a test.** The lifetime owner already receives its two other nondeterministic inputs, the signal source and the `Clock`, through constructor injection, and its module doc says so; the handle's two operations are the third input, injected the same way. No logic, arm, yield or poll is added, and production behaviour and generated code are unchanged. It does not replace the handle with a simulation-shaped type.
- **Alternatives rejected.** (ii) Option F, a `#[cfg(test)]` unit test in `src` driving the real `ServeHandle` through `run_with_adapters` over Sim ports: it starts a real server (listener, stores, supervisor) in a CLI test and induces a shared-network fail-stop inside it, which is what `testing.md` § "Classify external execution before writing it" says CLI tests never do ("never against a started server"); the lint's `tests/` scope does not make a started server in `src` acceptable. The probe-refusal unit test (A6) differs: it refuses before any server starts. A module-private trait on the `pub` `run` trips `private_bounds` under `-D warnings`, and a `pub` trait adds API for no gain. Keeping the four tests booting a server changes the done condition (OQ-7 (c)); moving the logic to the control plane is a production refactor; asserting only `exit_code()` and `FAIL_STOP_OUTER_BOUND` loses precedence, the bound and the no-sleep property (SC1).
- **Resulting tests (CLI-U, `serve_lifetime.rs`).** Interrupt stops a healthy serve with status 0 and arms no sleep; a fail-stop request wins over a ready signal and exits 1; a fail-stop whose shutdown never ends is abandoned at `FAIL_STOP_OUTER_BOUND` on the injected clock. The server halves (real nft fault) are the control-plane test in the destination table.

## Wave: DISTILL / [REF] Prior wave reading and reconciliation

Wave: DISTILL (2026-12-28). Mode: infrastructure, brownfield (D1, D2). No `.feature` file is created (`.claude/rules/testing.md` § "Testing"); scenarios below are specifications, executable tests are Rust. Language: Rust (`Cargo.toml`). State-delta port, infrastructure policy file and Python-pilot artifacts do not apply (Rust project, `testing.md` governs).

Read (checklist):

- ✓ `feature-delta.md` DISCUSS sections (inventory, slices, stories US-CTO-1 to 7, DoD, KPIs, OQ-1 to OQ-9, rulings)
- ✓ `feature-delta.md` DESIGN sections (approvals, reuse analysis, destination table, OQ-4 drop list D1-D30, OQ-5, OQ-7, OQ-8, guidance edits, slice order, validation items, Changed Assumptions, additions A1-A7, Gap 1)
- ✓ `design/upstream-changes.md`; ✓ `slices/slice-01..10` (briefs read; DESIGN supersedes where they differ, allowlist counts 36 → 33 → 25 → 18 → 17 → 15 → 14 → 11 → 6 → 0)
- ✓ `.claude/rules/testing.md` (RED scaffolds, test placement, root conformance, DISTILL fault injection, DELIVER cadence, metal grammar); ✓ `.claude/rules/domain-naming.md`; ✓ `.claude/rules/design.md`, `development.md`, `spike.md` (as loaded project rules)
- ✓ `crates/overdrive-cli/CLAUDE.md`, `tests/conformance/CLAUDE.md` (via the project instruction set; not edited)
- ⊘ `docs/product/architecture/brief.md`, `docs/product/journeys/*.yaml`, `kpi-contracts.yaml`: not read; DESIGN states the test topology there does not change and D1 makes the feature infrastructure-only. ⊘ `discuss|design|devops/wave-decisions.md`: do not exist for this feature; the wave decisions live in `feature-delta.md` ("Locked decisions", "Changed Assumptions") and `design/upstream-changes.md`. ⊘ `devops/`: absent, default environment (native Metal) applies.
- ⊘ Final Wave Review Gate (four Haiku reviewers): not run by this agent; the dispatching orchestrator owns it (`design.md` § "Every DESIGN review round" analogues and `development.md` § "Delegate code scrutiny").

**Reconciliation result: passed, 0 contradictions.** Every difference between DISCUSS and DESIGN is recorded in "Changed Assumptions" or `upstream-changes.md` and approved on 2026-12-28 (slice 01 gains file 32; file 7 moves to slice 03; AC3.2 split 4 + 4; AC5.4 four decoder tests; D28/D29/D30 drops; A7 in scope (slice 10, `workload_describe.rs` re-placed `host_pure`, `guest_end_observed_real_vmm.rs` moved to the control plane); K3 counts the 36; tunnel client in `tests/conformance`; `TeardownBound` and the decoder not promoted). The DESIGN slice table, its "Destination counts" and the DISTILL baseline agree on slice sizes (7, 23, 31, 9, 29, 11, 24, 21, 19 = 174). Two DESIGN statements were checked and found sound, not contradicting: V9 (below) and D26's condition (below).

DESIGN conditions that DISTILL resolves:

- **D26 (conditional drop of the `Memory:` line).** Condition met. The golden-asserting test is `acceptance/render_workload_describe.rs::non_pending_allocations_render_byte_identically` (`:1449`), which compares the render to `ND295_SERVICE_GOLDEN` and `ND295_JOB_GOLDEN`, both of which carry `Memory:        1KiB`. The render path is `writeln!(out, "Memory:        {}", row.resources.memory)` (`render.rs:680`), the same `Display` the dropped assertion read. The drop stands; the golden covers the line's shape for a row, and the 2 GiB literal is not pinned by it (stated, not hidden; no new test proposed).
- **V9 (CLI wording around `ControlPlaneError`).** The CLI wraps a boot error as `CliError::Transport { endpoint, cause }` whose `Display` is `failed to reach overdrive control plane at {endpoint}: {cause}` plus a fixed hint line (`http_client.rs:72-76`). It adds framing, no VM, probe or Landlock wording. The wording moves with the control-plane tests, asserted on the typed `ControlPlaneError` `Display`; no extra CLI-S assertion is needed.

## Wave: DISTILL / [REF] Baseline accounting (KPI K2)

Oracle: `docs/feature/cli-tests-own-cli-surface/distill/baseline-inventory.md`, pinned from source (no Metal run), cross-checked by two independent counts (an attribute-aware extractor and `grep -cE '#\[(tokio::test|test)'` per file), both **174**.

| Quantity | Value |
|---|---|
| Test fns in the 36 allowlisted files | 167 (33 test-bearing files; the three fixtures 9, 18, 28 hold none) |
| Test fns in the two off-list files (`guest_activation_bound.rs` 2, `nested_virtualization_admission.rs` 5) | 7 |
| Total baseline | **174** |
| Per slice | S1 7, S2 23, S3 31, S4 9, S5 29, S6 11, S7 24, S8 21, S9 19 (matches DESIGN) |
| Unmapped | **0** |
| Mapped to one destination (whole move) | CONF 82, CP 27, CLI-S 29, CLI-U 6, HOST 5, LIB 5 |
| Mapped to a split (each assertion in exactly one part, "Split assertion mapping") | 18 |
| Dropped whole (D4, D28) | 2 |
| Rows carrying a drop | D1-D30 each used by at least one row (D14 by three, D30 by row 155); every one of the 30 ids appears |

Counts above are first-named destinations per source fn. The A7 tests are outside this table (next subsection). Destination parts (a split counts once per part) are DESIGN's "Destination counts" table; DISTILL pins part names below, so DELIVER's accounting check is: every baseline row has its named destination in `nextest list` of the destination package, or its drop id.

**Outside the 174: the Addition A7 tests (28).** `workload_describe.rs` (27 tests, one `#[overdrive_test(guest = "cgroup-default")]` each, two of them in the nested module `capacity_wait_empty_state`) is re-placed in place: each declaration becomes `#[overdrive_test(host_pure)]`, names and bodies unchanged. `guest_end_observed_real_vmm/facts.rs::the_end_of_a_real_vmm_carries_the_kill_that_ended_it_while_the_exit_gate_is_still_closed` (1 test, with its `guest_end_observed_real_vmm.rs` support module) moves to `crates/overdrive-control-plane/tests/integration/guest_end_observed_real_vmm{.rs,/facts.rs}`, name kept, gate `integration-tests` + `kvm-tests`, placement `guest = "cgroup-default", profile = "nested-launch"` unchanged, no Cargo change. Neither is split or dropped, so tests lost 0 and tests added 0. Each of the 28 has a row in `baseline-inventory.md` § "Outside the 174" and is checked by slice 10's K3 observables (below). The 174, the per-slice sizes and the 36 + 2 allowlist arithmetic do not change.

**DISTILL's counts where they differ from DESIGN's tables.** (1) Slice 03 intermediate allowlist counts: files 10, 16, 24 and 25 are allowlist entries; `guest_activation_bound.rs` and `nested_virtualization_admission.rs` are off-list, so 03a is 25 to 21 and 03b (files 7, 19, 20) is 21 to 18 (DESIGN's "25 to 20" counts the two off-list files as entries). The slice end counts are unchanged. (2) CLI-U parts of slice 08 are **three** (`an_operator_interrupt_stops_a_healthy_serve_with_status_zero`, which also carries D30's two verdicts, `a_shared_network_fail_stop_wins_over_a_ready_interrupt_and_exits_status_one`, `a_shared_network_fail_stop_shutdown_is_abandoned_when_the_ten_second_bound_elapses`); DESIGN's "S8 4" included a fourth test (a shutdown that ends in a typed error) that has no source twin and covers no baseline assertion, so it is not carried; DESIGN's Gap 1 "Resulting tests" parenthetical "(including a typed error)" and its "DISTILL note: building the typed shutdown error" are therefore not exercised by any test (they are DESIGN text; the architect owns any edit). CLI-U in total is 8 parts (S3 5, S8 3), not 9.

Observed baseline facts that DESIGN did not state and DELIVER needs:

- The only source test with a pending marker is `scheduled_vm_workload_reaches_running_when_its_first_firing_becomes_due` (`#[should_panic(expected = "RED scaffold")]`, `guest = "cgroup-default"`), which keeps both (AC4.4). No source test carries `#[ignore]`.
- 115 of the 174 source tests sit behind a `kvm-tests` gate (file-level, plus one fn-level on `a_deployed_volume_workload_launches_through_the_composed_volume_pool`); 81 of them are whole moves to `tests/conformance`, where only `integration-tests` is declared and the guest placement supplies KVM (DESIGN contract on `GuestWorld::boot`). The inventory's `+kvm` marker shows which.
- `every_d7_decoder_and_oracle_error_fails_closed` is a `proptest!` body (`guest_stack_mtls_egress.rs:2375-2380`); it keeps its case count.

## Wave: DISTILL / [REF] Scenario list, tags and strategy

| Item | Value |
|---|---|
| Walking skeleton | None (D2, brownfield, no operator-visible behaviour). Slice 01 is the learning probe for the conformance real-guest lane (`GuestWorld`, kill/reboot); it is not a skeleton |
| Tags | `@infrastructure` on every slice spec; `@driving_port` (`run_server` through `PublicApi`; a CLI handler for CLI-S; `run_with_adapters` for CLI-U; `placement-lint` for S10); `@real-io` on every guest-placed conformance and control-plane boot test; `@kpi` K1-K5 as measured per slice; `@contract-shape:<shape>` is carried by the source test's `CONTRACT_SHAPE` doc line and is preserved by every move |
| Error and edge share | The moved suite is 40%+ refusal and fault tests by construction (node-file and probe refusals, tunnel refusals, boot-failure causes, fault matrix, teardown causes); no new happy-path scenarios are added |
| Tiering | Tier A only (production composition, example-based). No Tier B state machine: the input space is fixed by moved tests |
| PBT | Unchanged. The one proptest (`every_d7_decoder_and_oracle_error_fails_closed`) stays; layer 3+ sad paths stay example-based |
| Adapter coverage (Mandate 6) | Every moved real-guest test keeps its real adapters; the new `GuestWorld` runs the production composition over `NodeAdapters::host`. No adapter is added; no adapter loses its only real-I/O test (the CLI-S and CLI-U tests are additions of a scripted layer, the system halves keep their real-I/O tests at the owner) |
| Driving-adapter coverage | Every CLI entry that source tests drove (`deploy`, `describe`, `stop`, `restart`, `tunnel`, `serve`) keeps at least one CLI test that does not boot a server: deploy/describe/restart/cluster/node/route/render in CLI-S, `serve` refusals and lifetime in CLI-U, `tunnel` refusals/pumps/`ConnectionLost` in CLI-S (S3 and S9) |
| Scaffolds | None committed. See "RED classification" for why `#[should_panic]` markers are not applicable here and what replaces them |

## Wave: DISTILL / [REF] Per-slice acceptance specifications

Common to every slice (SC1-SC6, DoD 1-9). Observables named once here, used below by name:

- **O-allow** = `grep -cE '^    "crates/overdrive-cli/tests/' xtask/src/placement_lint.rs` over the `CLI_SERVER_BOOT_ALLOWLIST` block (until slice 10 deletes it); equals the stated count.
- **O-lint** = `cargo xtask metal run -- cargo xtask placement-lint` exits 0 and prints no `unplaced`, `conflict`, `missing-fixture`, `cli-test-starts-server` or `stale-cli-server-boot-allowlist` line. `conformance-lint` and `dst-lint` also exit 0.
- **O-list(pkg, stem)** = `cargo xtask metal run -- cargo nextest list -p <pkg> --features integration-tests,kvm-tests -E 'test(<stem>)'` names exactly the baseline fns mapped to it (names from `baseline-inventory.md`).
- **O-gone(path)** = `test ! -f <path>` for a moved file; `grep -n 'mod <stem>;' crates/overdrive-cli/tests/integration.rs` returns nothing.
- **O-green** = an ordinary native Metal run (`substrate=native`) of the destination test ids passes (`cargo xtask metal run -- cargo nextest run -p <pkg> --features integration-tests,kvm-tests -E 'test(<stem>)'`). Each moved real-guest test is also shown RED once with its stimulus withheld (SC6, AC1.3; shown, not retained).
- **O-acct** = every `baseline-inventory.md` row of the slice resolves to its destination in O-list or to its drop id; tests lost 0.
- **O-noboot** = `cargo xtask placement-lint` reports no finding for any file the slice emptied, and `grep -rln 'run_server\|run_with_adapters\|serve::run\|serve_fixture' crates/overdrive-cli/tests/<moved files>` is empty (files gone).
- **O-wall** = the Metal wall time of `cargo xtask metal run -- cargo nextest run -p overdrive-system-conformance --features integration-tests`, recorded in the slice evidence (validation budget).

### Slice 01 — conformance real-guest lane (7 tests; allowlist 36 → 33)

- **Given** `tests/conformance` has `GuestWorld` (boot, `kill`, `reboot`, `shutdown`, `tear_down`) built on the factored `VmLifecycleWorld` boot, and `PublicApi::{alloc_status, restart_workload}` exist and are called by `RouteNode::restart`, the gateway world's `restart_workload` and `VmLifecycleWorld`'s status parsing (no second implementation of either request remains).
- **When** Marcus runs the conformance package on Metal.
- **Then** the four `guest_public_dns` tests, the two `nested_virtualization_guest` tests and `a_serve_crash_just_after_the_vmm_is_spawned_leaves_nothing_outside_a_scope_boot_reclaims` pass under their original names (O-list, O-green); `integration/{guest_public_dns,nested_virtualization_guest,vm_crash_mid_launch}.rs` are gone (O-gone); O-allow = 33; O-lint clean; `tests/conformance/Cargo.toml` has no `overdrive-cli` dependency (`cargo tree -p overdrive-system-conformance | grep overdrive-cli` empty); the crash test's crash is `GuestWorld::kill` and its reboot `GuestWorld::reboot` (no CLI helper); O-wall recorded before the first move and after the last (growth beyond the boot-count arithmetic of DESIGN's validation budget goes to the user).
- Placement: `#[overdrive_test(guest = "cgroup-default", profile = "nested")]` for the six DNS and nested-virtualization tests; `profile = "nested-launch-rustc"` for the crash test.

### Slice 02 — scripted control plane, CLI surface (23 tests; allowlist 33 → 25)

- **Given** `crates/overdrive-cli/tests/common/scripted_control_plane.rs` exists (shape below), is `#[path]`-included by both `acceptance.rs` and `integration.rs`, and the three inline copies (`route_withdraw_error_mapping.rs`, `workload_delete_stream_end.rs`, `acceptance/service_kind_vm_workloads.rs` twice) use it.
- **When** the 8 files (1-6, 11, 12) are converted.
- **Then** each CLI-surface assertion is a host_pure test whose scripted answer is stated in the test (O-list(`overdrive-cli`, stem)); "before any HTTP call" asserts `plane.requests()` is empty; `service_submit_streaming_cli_dispatch` asserts a Stable Service summary with no tolerated-error branch (AC2.5); the system halves exist as named parts: `cluster_status_booted_registry`, `submit_service_vm_driver_intent`, `submit_udp_service_intent` in the control-plane suite (O-list(`overdrive-control-plane`, stem)); no file of the eight starts the server (O-noboot); `serve_fixture` is still imported by other files so it stays; O-allow = 25; the scripted-helper file itself passes `placement-lint` (it spells neither `ServerConfig` nor a boot token); D1-D11 hold (named covering tests exist: `node_health_writer_runs_at_boot`, `submit_round_trip`, `describe_round_trip`, `submit_job_idempotency`).
- Optional cut by file (DESIGN): 02a = helper + 1, 3, 4, 5, 11, 12 (allowlist 33 → 27); 02b = 2, 6 (27 → 25).

### Slice 03 — server contracts without a guest (31 tests; allowlist 25 → 18)

- **Given** `node_adapters_with_vm(&config, VmPorts)` exists in `crates/overdrive-control-plane/tests/common/node_adapters.rs` and is the one place that replaces `vm.vmm`/`vm.beacon`; the CP-local `boot`/`deploy_job`/`recording_vmm`/`vm_job` module is private to the CP integration binary.
- **When** files 7, 10, 16, 19, 20, 24, 25 and the two off-list files move.
- **Then** the four `operator_tunnel_refusals` tests assert status, `error`, message and `field` through a plain reqwest GET with the CA pinned (no `danger_accept_invalid_certs`); the 4 + 4 `node_configuration` split holds (4 boot-fact tests in the control plane under their names, 4 refusal tests in `src/commands/serve.rs` under their names, which are **already authored and green**, see "New tests"); `serve_probe_refusal`'s test is the CLI-U `serve_refuses_to_start_when_cgroup_fs_probe_fails`; the five `nested_virtualization_admission` tests assert the HTTP status and typed body (describe 404 for the refused id); `walking_skeleton` leaves CLI-S whole (D12, D13, D29) except `config_file_remains_on_disk_after_serve_shutdown` in the control plane; O-allow = 18; O-lint clean; `guest_activation_bound` and `nested_virtualization_admission` are gone from the CLI (they were not on the allowlist, so O-gone is their observable, not O-allow).
- Optional cut: 03a = 10, 16, 24, 25, gab, nva (25 → 21: only 10, 16, 24, 25 are allowlist entries, gab and nva are off-list); 03b = 7, 19, 20 (21 → 18).
- The CLI-S refusal-stdout test `a_scripted_tunnel_refusal_prints_nothing_to_stdout` belongs to this slice (it needs only `Answer::Json`, which slice 02 landed) and is GREEN on arrival; it is shown RED once with the scripted refusal withheld (a 101 answer or a 200). The three other scripted tunnel tests are slice 09's.

### Slice 04 — gateway Route surface (9 tests; allowlist 18 → 17)

- **Given** the control-plane suite owns `gateway_status_wire` and `tests/conformance/tests/public_ingress_gateway.rs` holds the gateway-disabled and invalid-id parts.
- **Then** the nine source tests resolve per the inventory (3 CLI-S whole, 3 splits, 2 CP whole, 1 CONF with a partial drop); the rendered three lines, InvalidSpec (zero requests received) and both stream modes are CLI-S; `public_ingress_gateway.rs` is gone; O-allow = 17; O-lint clean; D15-D18 hold with their named covering tests present.

### Slice 05 — VM run and stop (29 tests; allowlist 17 → 15)

- **Given** (before file 15 leaves) `vm_fixture` carries `stage_rootfs_with_extra_binary[ies]`, `build_spin_binary`/`build_static_binary`, `seal_packet_socket`, `PACKET_SOCKET_SEAL_SETTLE`; `overdrive-testing::vmm_process` carries the `/proc` readers and `vsock_cid`; `shared_staging_root` importers use `default_staging_root()`; the CLI-only TOML helpers (`write_toml`, `config_path`, `vm_job_toml`, `server_tmp_on_staging_root`, `poll_until_*`, `TeardownBound`) have moved into `vsock_support.rs` so no remaining CLI file imports from the files that leave.
- **Then** `vm_stop_restart_and_vmm_death` (15) and `vm_walking_skeleton` (14) resolve per the inventory: 9 + 9 CONF under their stems with the in-file `GuestControlVmm`/`GuestControlBeacon`/`GuestControlScript`/`LifecycleTraceLayer` doubles moved with them; 4 + 1 HOST (`vmm_launch_confinement`, `vmm_launch_seccomp`); 1 + 3 CP (`vm_start_failure_classification`, `vm_driver_composition_refusals`); 2 CLI-S (D25, D27); both files gone; no copy of a promoted helper remains in the CLI (`grep -rn 'fn stage_rootfs_with_extra_binary\|fn build_spin_binary\|fn proc_status_ids' crates/overdrive-cli` empty); O-allow = 15; O-lint clean; the host tests need `kvm-tests` and run on Metal with that feature.
- Optional cut: file 14 then file 15.

### Slice 06 — VM reclaim (11 tests; allowlist 15 → 14)

- **Then** the 11 `vm_reclamation_tier3` tests run as `tests/conformance/tests/vm_reclamation.rs` (the one stem rename), the unclean shutdown being `GuestWorld::kill` and the reboot `GuestWorld::reboot`, rows read with `PublicApi::alloc_status`; `vm_reclamation_tier3.rs` is gone; O-allow = 14; O-green.

### Slice 07 — VM boot, sizing, volumes (24 tests; allowlist 14 → 11)

- **Then** `vm_boot_failure_vocabulary` resolves per the inventory (8 CONF incl. 2 partial, 2 CP, the RED scaffold kept with `#[should_panic(expected = "RED scaffold")]` and its guest placement, AC4.4) and the eight render halves are rows of one CLI-S table test `workload_describe_names_each_vm_boot_failure_cause` (D21 drops the `VmKernelNotFound` row); `vm_resources_sizing` (4) and `volume_survives` (9, `profile = "volume-pool"`) are CONF (D23, D26); the three files are gone; O-allow = 11; O-lint clean.

### Slice 08 — vsock and guest stack (21 tests; allowlist 11 → 6)

- **Given** the crafter step "run_with" has landed (ownership split) and `kill_serve_owner` is already gone from tests.
- **Then** `vsock_fault_matrix` (5), `vsock_density` (2, at 3 VMs under `nested`), `vsock_walking_skeleton` (1) and `guest_stack_mtls_egress` (9: 2 + 1 CONF, 4 decoder tests + 1 harness test in `tests/conformance/src`, 1 dropped) pass at their destinations; `serve_lifetime_fail_stop` resolves to the CP real-nft test and the three CLI-U lifetime tests over `run_with` (the interrupt test also carries D30's two verdicts); the `Kill` path (`ServeSignal::Kill`, its `as_str` arm, `ServeExit::Killed` and its arm, the `Kill` arm of `stop`, `ServeHandle::kill_for_test`) is deleted in one crafter commit with `run_with` (`grep -rn 'ServeSignal::Kill\|ServeExit::Killed\|kill_for_test\|kill_serve' crates/overdrive-cli` empty; `overdrive_control_plane::ServerHandle::kill_for_test` stays); `serve_lifetime_support.rs` is gone; the `vsock-density` benchmark family and its catalogue row exist and its generated smoke test passes in a nested guest within the family's 600 s bound (V10: if it does not fit the nextest budget, DELIVER surfaces it to the user); O-allow = 6; O-lint clean; `conformance-lint` clean.

### Slice 09 — operator tunnel and fixture retirement (19 tests; allowlist 6 → 0)

- **Given** (before files 27 and 29 are deleted) the scripted upgrade route (A1) and the three CLI tunnel tests exist (two pump tests of A2 and the `ConnectionLost` test) and pass, so the CLI's stdin-to-frame translation and the `ConnectionLost` mapping are never untested at any commit.
- **Then** `operator_tunnel_routing` (6), `operator_tunnel_session` (7), `operator_tunnel_teardown` (6) run through `UpgradeClient` in `tests/conformance`; `a_guest_that_closes_first_is_not_reported_as_a_platform_fault` etc. keep their names; `serve_fixture.rs`, `vsock_support.rs`, `operator_tunnel_support.rs` and the three test files are gone; `grep -rn 'overdrive_cli::commands' tests/conformance` is empty; O-allow = 0 entries (the const may still exist until S10); no CLI test starts the server.
- **Deletion obligation (transitional duplicate).** `vsock_support.rs` still carries its own `ConsoleCapture`, `alloc_of` and `console_of`, duplicated by `tests/conformance/src/guest_lane.rs` since slice 01. Deleting `vsock_support.rs` removes the duplicate; the conformance copies are the survivors, and no importer may be re-pointed at the CLI copy.

### Slice 10 — close-out (0 baseline tests, 28 A7 tests outside the 174; allowlist 0 → 0)

- **Given** slices 01-09 are green and the allowlist is empty. The end-shape test module lands only here (step 10-a), never earlier: until then the existing allowlist-taking tests, including the existing `the_workspace_cli_tests_hold_to_the_rule`, stay in the tree and keep guarding slices 01-09; no earlier slice edits `placement_lint.rs`'s test module (their allowlist entries are removed by editing the `CLI_SERVER_BOOT_ALLOWLIST` data in the move commit, P5).
- **Then** (A7) the 27 `workload_describe.rs` tests are placed `host_pure` (`cargo nextest list -p overdrive-cli --features integration-tests -E 'binary(integration) & test(workload_describe)'` names 27, none guest-placed; `grep -c 'guest = "cgroup-default"' crates/overdrive-cli/tests/integration/workload_describe.rs` is 0) and `guest_end_observed_real_vmm` is gone from `overdrive-cli` and listed in `overdrive-control-plane` under its name (`grep -rn guest_end_observed crates/overdrive-cli` empty; `mod guest_end_observed_real_vmm;` removed from `integration.rs`); K3 reads 0 over the 33 test-bearing files of the 36, the two off-list server-booting files and the two A7 files.
- **Then** `CLI_SERVER_BOOT_ALLOWLIST`, the `stale-cli-server-boot-allowlist` rule (both emit sites), the `allowlist` parameter and the three allowlist-only tests are deleted and the end-shape test module of "New tests" is in place (one commit with the production deletion; see "DELIVER ownership split" for the compile ordering); `cargo xtask metal run -- cargo nextest run -p xtask -E 'test(placement_lint)'` passes including `the_workspace_cli_tests_hold_to_the_rule` in its end shape; the guidance edits 1-7 of DESIGN are applied and `grep -rn "428" crates/overdrive-cli xtask/src/placement_lint.rs .claude/rules` returns nothing that describes a pending migration (AC7.4); the nextest CLI catch-all (`package(overdrive-cli) & binary(integration)`) and the dev-dependencies and `kvm-tests = []` feature no CLI test uses are removed (each decided by compile); `placement-lint` still rejects a CLI test that calls `run_server` (the existing `a_file_that_starts_the_server_is_reported_with_the_rule_and_remedy` and `every_server_boot_surface_is_detected`).

## Wave: DISTILL / [REF] Split assertion mapping

Every split test's assertions, each in exactly one part (AC3.3). Part names are pinned here (DESIGN: "DISTILL pins the exact name of each other part"); the part that carries the dominant assertions keeps the source name. Drops are the approved ids D1-D30 only. Paths: CP = `crates/overdrive-control-plane/tests/integration/`, CLI-S under `crates/overdrive-cli/tests/`.

| Source test | Part (destination::name) | Assertions it carries | Dropped |
|---|---|---|---|
| `service_kind_vm_workloads::detached_service_deploy_forwards_vm_driver_without_parallel_request_shape` | CP `submit_service_vm_driver_intent.rs::` same name | persisted `WorkloadIntent::Service.driver == WorkloadDriver::Vm{command,args,kernel,rootfs}` read back from the store | none |
| | CLI-S `acceptance/service_kind_vm_workloads.rs::detached_service_deploy_with_vm_driver_reports_accepted_and_workload_id` | `output.workload_id`; "Accepted." from a scripted 200 | |
| `cluster_and_node_commands::cluster_status_against_in_process_server_returns_typed_output_with_reconciler_registry` | CP `cluster_status_booted_registry.rs::` same name | `mode == "single"`, `region == "local"`, broker `queued == 0` and `cancelled == 0` after settle, registry contains `noop-heartbeat`, all from a booted `run_server` | `dispatched >= 1` (D2) |
| | CLI-S `integration/cluster_and_node_commands.rs::cluster_status_renders_typed_output_from_scripted_cluster_info` | `cluster status` typed output from a scripted `/v1/cluster/info` body | |
| `deploy_udp_walking_skeleton::deploy_udp_service_is_accepted_and_persisted_intent_carries_proto_udp` | CP `submit_udp_service_intent.rs::` same name | persisted intent has exactly one UDP listener on 5353 and no TCP listener | `Inserted` (D9) |
| | CLI-S `integration/deploy_udp_walking_skeleton.rs::deploy_udp_service_renders_accepted_with_workload_id` | "Accepted.", `workload_id == "dns-resolver"` | |
| `operator_tunnel_refusals::an_unknown_service_is_refused_naming_it_and_listing_the_declared_services` (and the other three, whole) | CP `operator_tunnel_refusals.rs::` the four source names | status, `error`, message, `field`; stdout is not a CP concern | none |
| | CLI-S `acceptance/tunnel_cli_surface.rs::a_scripted_tunnel_refusal_prints_nothing_to_stdout` (new) | a scripted 404, 409 `tunnel_not_vm_service`, 409 `tunnel_port_not_declared`, 409 `tunnel_no_running_instance`, 409 `tunnel_alloc_not_running` and 502 `tunnel_guest_refused` (each body built by the control plane's `to_response`) give `CliError::Tunnel{Refused{status, body}}` with the message verbatim and empty stdout; carries the empty-stdout assertion of all four source tests | |
| `public_ingress_gateway::route_deploy_on_a_gateway_disabled_node_is_rejected_before_the_spec_is_parsed` | CONF `public_ingress_gateway.rs::` same name | POST of a valid and of an unparsable Route on a gateway-disabled node: 409 `gateway_disabled`, "public ingress gateway is disabled", no `field`, no route or gateway intent key | none |
| | CLI-S `integration/public_ingress_gateway.rs::route_deploy_on_a_gateway_disabled_node_maps_409_to_http_status_in_both_stream_modes` | scripted 409 maps to `HttpStatus` in both stream modes | |
| `public_ingress_gateway::the_operator_client_declares_conflicts_and_rejects_withdraws_and_reads_status` | CLI-S same name | `ApiClient::submit_route`, `withdraw_route`, `gateway_status` map scripted 201, 409, 400, 200 | declare 201, 409 naming both ids, `Withdrawn`/`Unchanged` (D16) |
| | CONF `public_ingress_gateway.rs::a_route_post_with_an_invalid_id_answers_400_validation_naming_the_id` | 400 `validation` naming `id` | |
| | CP `gateway_status_wire.rs::the_gateway_status_projects_enabled_and_the_configured_address` | `GET /v1/gateway/status` projects `enabled` and `configured_address 127.172.0.1:443` | |
| `public_ingress_gateway::a_status_point_read_failure_is_a_redacted_500_and_the_next_read_recovers` | CP `gateway_status_wire.rs::` same name | after the fault is lifted via `IssueFaultStore`, the next read recovers | nothing dropped; the redacted-500 wire body is asserted in the CP test (D17 reversed) |
| | CLI-S `integration/public_ingress_gateway.rs::a_scripted_status_500_maps_to_http_status` | scripted 500 maps to `HttpStatus` | |
| `vm_boot_failure_vocabulary::{missing_configured_rootfs_is_named_precisely_and_leaks_no_vm_resources, hypervisor_removed_after_composition_names_every_searched_path, guest_that_never_beacons_reports_the_boot_deadline_and_console_tail, guest_that_dies_before_beaconing_reports_the_hypervisor_exit_and_console_tail, kernel_replaced_with_an_incompatible_image_reads_as_a_format_problem, unservable_rootfs_directory_names_the_directory_and_the_clone_requirement}` | CONF `vm_boot_failure_vocabulary.rs::` same names | typed reason in the row plus `assert_no_allocation_scoped_vm_residue` | none |
| `vm_boot_failure_vocabulary::{unmapped_start_failure_reads_as_unclassified_and_preserves_its_verbatim_cause, absent_vm_capability_names_what_is_missing_not_an_internal_platform_error}` | CP `vm_start_failure_classification.rs::` / `vm_driver_composition_refusals.rs::` same names | typed reason (`SimVmm.inject_persistent_create_failure` for the first; `driver.vm.not_composed` with `PATH` hiding the hypervisor and `#[serial(env)]` for the second) | none |
| (the eight render halves above) | CLI-S `acceptance/render_workload_describe.rs::workload_describe_names_each_vm_boot_failure_cause` (new, table-driven, one row per source test, in the order of the six + the two CP names) | over a constructed snapshot per cause, eight rows (`VmRootfsNotFound`, `VmHypervisorAbsent`, `VmBootDeadlineExceeded`, `VmGuestExitUnreported`, `VmKernelFormatUnsupported`, `VmConfinementUnavailable { control: UidDrop }` read off `unservable_rootfs_directory_...:2481` with label `VM confinement control uid_drop unavailable: {detail}`, and two `DriverInternalError` renders: the unclassified start failure with its verbatim cause and the absent VM capability): the render contains `reason.human_readable()` and the verbatim detail when not already contained (oracle: `assert_named_cause_is_rendered`, source `:398`) | `VmKernelNotFound` row (D21) |
| `serve_lifetime_fail_stop::a_shared_network_fail_stop_wins_over_a_ready_interrupt_and_exits_status_one` | CLI-U `serve_lifetime.rs::` same name | internal request wins over a ready SIGINT (signal not consumed), the 10 s outer bound armed exactly once on the injected clock, the request is the delivered one, `DrainedBeforeExit`, exit status 1 | none |
| | CP `shared_network_fail_stop_real_nft.rs::the_real_nft_loss_reaches_the_shutdown_request_within_the_deadline` | with the real nft fault the typed request `RecoveryDeadlineExceeded` plus `IpRules` appears on `ServerHandle::shutdown_requested()` within the deadline (the first verdict of the 633 and 724 sources, once) | |
| `serve_lifetime_fail_stop::a_shared_network_fail_stop_shutdown_is_abandoned_when_the_ten_second_bound_elapses` | CLI-U `serve_lifetime.rs::` same name | exactly 10 s armed, abandoned when 10 s pass on the injected clock, `AbandonedAtExit`, exit status 1 | none |
| | CP `shared_network_fail_stop_real_nft.rs::the_real_nft_loss_reaches_the_shutdown_request_within_the_deadline` | as the row above (one CP test serves both sources) | |
| `operator_tunnel_teardown::shutting_down_serve_with_a_stalled_operator_drops_the_connection_and_reports_connection_lost` | CONF `operator_tunnel_teardown.rs::` same name | the session reader sees EOF with no `END`; shutdown returns | none |
| | CLI-S `acceptance/tunnel_cli_surface.rs::a_scripted_upgrade_then_drop_maps_to_connection_lost` (new; needs A1) | `CliError::Tunnel{ConnectionLost}` and empty stdout | |

Whole-test CP/CONF/HOST moves, whole-test CLI-S rewrites and the other partial drops need no mapping row: the inventory names their destination and drop id, and the part list above is exhaustive for splits (18 source tests: 1 + 1 + 1 + 1 + 8 vocabulary + 3 gateway + 2 lifetime + 1 teardown).

`a_repaired_shared_network_loss_never_ends_serve` (row 155) asserts, besides its server verdicts (pending through the window, no fail-stop event, `IpRules` detected, restore after detection, program repaired to the pre-fault identity, all CP), two CLI-owned verdicts: the injected clock arms no bound while the lifetime waits, and a later SIGINT stops the lifetime with exit status 0. DESIGN's D30 drops both from the control-plane part and assigns them to CLI-U `an_operator_interrupt_stops_a_healthy_serve_with_status_zero`, "strengthened to wait first". DISTILL's first spec of that test did not wait (the SIGINT was delivered before the lifetime started, so no interval existed and the "no sleep armed" check could not distinguish a lifetime that arms a timer while waiting from one that never does), so D30's covering test did not cover the wait. The spec below holds the lifetime pending through an interval before delivering the SIGINT.

## Wave: DISTILL / [REF] New tests (authored bodies)

"New" means a test with no source twin, or a part whose assertions the source did not isolate. Moves and split parts are the existing bodies, edited by the acceptance designer in DELIVER (they are not repeated here). Authored now, and why each is live, spec-only or derived:

| Test | Where | Status |
|---|---|---|
| `serve_refuses_to_start_when_cgroup_fs_probe_fails` | `crates/overdrive-cli/src/commands/serve.rs` `#[cfg(test)] mod refusals_before_the_server_starts` | **Landed, green** (compiles and passes on Metal today; the behaviour exists, so a `should_panic` pending marker would be wrong) |
| `sad_a_reserved_vsock_port_refuses_boot_naming_the_section_and_key`, `sad_an_invalid_node_id_refuses_boot_naming_the_section_and_key`, `sad_an_incomplete_dataplane_section_refuses_boot_naming_the_section`, `sad_a_missing_node_file_refuses_boot_naming_the_path` | same module, nested `mod node_file` (default lane, same as the probe test) | **Landed, green** (the four CLI-U node-file refusal tests, names kept, AC3.2) |
| three serve-lifetime tests | `serve_lifetime.rs` `#[cfg(test)]` | spec-only below: the seam (private `run_with`) does not exist |
| the refusal-stdout test (slice 03) and three scripted tunnel tests (slice 09) | `tests/acceptance/tunnel_cli_surface.rs` | spec-only below: the first needs the slice-02 helper (GREEN on arrival once it exists); the three need the A1 upgrade route in the helper, which does not exist |
| the end-shape `mod tests` (six unit tests, two of them rewritten, and the workspace guard) | `xtask/src/placement_lint.rs` | spec-only below: the end shape does not compile against today's `scan_cli_sources(&sources, allowlist)` |
| `vsock_density` at 3 VMs | `tests/conformance/tests/vsock_density.rs` | derived: edit list below (the body is the source body re-parameterised, not new) |
| `vsock-density` benchmark family and its generated smoke test | `crates/overdrive-bench-families/src/families/vsock_density.rs` | contract pinned below; body not authored (Proposal P3) |
| `workload_describe_names_each_vm_boot_failure_cause`, the CP parts, the new CONF part `a_route_post_with_an_invalid_id_answers_400_validation_naming_the_id`, the new CLI-S parts | see "Split assertion mapping" and "Observables of the new CLI-S parts" | derived from moved bodies in DELIVER; the CLI-S parts' scripted answer, observable and assertion are specified below |

### Landed: CLI-U refusals in `serve.rs`

Both modules call `run_with_adapters` over `SimCgroupFs` and an adapters builder that records that it ran, so no listener, store or guest exists. They share the `args`, `refused_boot` and `refusal` helpers and the event collector.

**The probe test** arms `inject_round_trip_mismatch` and asserts, each as the source `serve_probe_refusal.rs:153-205` did: (a) the refusal is `CliError::ProbeRefused` (not `Transport`) and its Display names the probe and carries the substrate cause (`CgroupFs probe refused`, `round-trip mismatch`); (b) a `health.startup.refused` event has `reason = cgroup_fs.probe` and a `cause` field that contains the typed probe error text (`CgroupFs probe round-trip mismatch`), not a flattened string; (c) no event whose name contains `preflight` fired; and the builder never ran. Not carried, each with its reason: the source's empty-`data_dir` and `!probe_root.exists()` checks (a `RealCgroupFs` probe-root artefact; under Sim nothing before the builder touches `data_dir`); and a trust-triple check, which this DISTILL first added and then **deleted from all five tests**: `run_with_adapters` writes the trust triple only after `run_server`, reachable only through the builder, so under this seam the assertion cannot fail and restates "the builder never ran" (asserted). DESIGN's "trust triple not written" for the node-file tests is discharged by that builder assertion.

**The four node-file tests** arm the probe to fail as well, so a refusal made after the probe would surface as `ProbeRefused` and fail the `NodeConfiguration` variant check: that is the "refused before probe, store or bind" ordering of `serve.rs:215-256`, asserted by one extra line, not by a separate test. Each asserts the source's exact `Display` text (file path, section, key), unchanged.

**Non-vacuity, shown on native Metal and retained as record only** (`distill/red-classification.md`): each of the five tests FAILS with its stimulus withheld (probe not armed; each bad node file replaced by a valid one; the missing file made to exist), on the intended assertion (`ProbeRefused` where `NodeConfiguration` is required, `Transport` where `ProbeRefused` is required); and the ordering was proven once by a one-off swap of the probe and `load_node_config` in production code, run on Metal, reverted and not retained: the four node-file tests then FAIL with `ProbeRefused`. The one-off swap is the only evidence that the ordering assertion can fail; no test of it is kept.

**Lane (one for both modules): the default lane.** The module is `#[cfg(test)]` only; the node-file module has no `integration-tests` gate. Reason: neither module starts a listener, store, subprocess or guest; the only real I/O is a `TempDir` private to the process, removed on drop, and the probe test needs one anyway; one lane keeps `cargo nextest run -p overdrive-cli` from silently omitting four of the five refusal tests. Placement: the crate default `overdrive_test_default!(host_pure)` (`src/lib.rs:16-20`); they run in the lib test binary, so `placement-lint` needs no declaration.

### Spec-only: serve lifetime over `run_with` (`serve_lifetime.rs`, slice 08)

**Status: unverified-compile.** These bodies are authored against a tree that has no `run_with`, so they have never been compiled. The first DELIVER paste (step 08-c) is expected to need the designer's fix-ups listed under "Compile risks" below, never a change of assertion.

**The bound shape the bodies assume** (the test-facing contract on the crafter's private `run_with`, Gap 1: "internal shape is the crafter's call"; no public item changes, no `cfg`, no named trait). Async-closure bounds, edition 2024 (`rust-version = 1.88`):

```rust
impl<S: ServeSignals> ServeLifetime<S> {
    pub async fn run(self, handle: ServeHandle) -> Result<ServeExit, CliError> {
        self.run_with(handle, ServeHandle::shutdown_requested, ServeHandle::shutdown).await
    }

    // private: no `pub`, not re-exported
    async fn run_with<H, R, D>(self, mut handle: H, mut requested: R, shutdown: D)
        -> Result<ServeExit, CliError>
    where
        R: AsyncFnMut(&mut H) -> ServeShutdownRequest,
        D: AsyncFnOnce(H) -> Result<(), CliError>;
}
```

`requested` is an async operation that borrows the handle mutably across its `.await` (the lending form a plain `FnMut(&mut H) -> Fut` cannot express); `shutdown` consumes the handle once, on whichever path ends the lifetime (`fail_stop` or `stop`). The bodies pass the two operations as method paths in the same positions production does, `run_with(handle, ScriptedHandle::requested, ScriptedHandle::shutdown)`; an `async fn(&mut self)` item satisfies `AsyncFnMut(&mut H)` and an `async fn(self)` item satisfies `AsyncFnOnce(H)`. If the crafter's private shape differs (P6), the designer edits the one call line per test; the assertions do not change.

**The doubles move, and their visibility changes.** `DrivenSignals`, `SignalDriver`, `driven_signals`, `RecordingClock` and the two `impl` blocks (`ServeSignals`, `Clock`) move out of `tests/integration/serve_lifetime_support.rs` into `mod tests` below, unchanged in body. In the support file they are `pub(super)` items of an integration-binary module under `#![allow(dead_code)]`; in `mod tests` they are plain private items, so the file-level `dead_code` allow is not carried (every method is used by the bodies below). `kill_serve_owner` is not moved (deleted with the Kill path in 08-b), nor its `ServeHandle` and `ServeSignal::Kill` imports. `serve_lifetime_support.rs` is deleted in the same commit (08-c), together with `serve_lifetime_fail_stop.rs` (its last importer).

**Compile risks** (the unverified part): (1) the `use` lines below were written without a compiler; (2) `tokio::spawn` needs the `run_with` future to be `Send` with the two async-closure bounds instantiated by method paths; if rustc cannot prove it, the designer drives the lifetime and the test steps in one task with `tokio::join!` instead of `spawn` (assertions unchanged); (3) `ServeShutdownRequest: PartialEq + Debug` is assumed for `assert_eq!`; (4) `ServeExit::exit_code()` and `FailStopCleanup: PartialEq + Debug` are used as the source tests use them.

```rust
#[cfg(test)]
#[allow(
    clippy::expect_used,
    clippy::doc_markdown,
    reason = "test code: `expect` names the broken precondition; CONTRACT_SHAPE is the contract-shape tag"
)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use async_trait::async_trait;
    use overdrive_core::guest_network::{
        ServeShutdownRequest, SharedGuestNetworkComponent, SharedGuestNetworkFailStop,
        SharedGuestNetworkFailStopCause,
    };
    use overdrive_core::traits::clock::Clock;
    use overdrive_sim::adapters::clock::SimClock;
    use tokio::sync::{Notify, mpsc, oneshot};

    use super::*;
    // Moved here from `tests/integration/serve_lifetime_support.rs`, bodies unchanged, visibility
    // `pub(super)` -> private: DrivenSignals, SignalDriver (deliver, consumed), driven_signals,
    // impl ServeSignals for DrivenSignals, RecordingClock (new, armed, wait_armed, advance),
    // impl Clock for RecordingClock. Not moved: kill_serve_owner.

    const OBSERVATION_BOUND: Duration = Duration::from_secs(30);

    fn ip_rules_request() -> ServeShutdownRequest {
        ServeShutdownRequest::SharedGuestNetwork(SharedGuestNetworkFailStop {
            component: SharedGuestNetworkComponent::IpRules,
            cause: SharedGuestNetworkFailStopCause::RecoveryDeadlineExceeded,
            attempts: 3,
            elapsed: Duration::from_secs(8),
        })
    }

    /// How the scripted handle's graceful shutdown ends.
    enum Ending {
        Immediately,
        AfterBoundArmed,
        Never,
    }

    /// The test's side of a scripted handle: it sends the internal request when the test says so,
    /// and is told when the lifetime owner is parked waiting for one.
    struct Control {
        request: oneshot::Sender<ServeShutdownRequest>,
        parked: Arc<Notify>,
    }

    /// The handle's two operations, scripted: the internal request arrives only when the test sends
    /// it; shutdown ends as `ending` says.
    struct ScriptedHandle {
        request: Option<oneshot::Receiver<ServeShutdownRequest>>,
        parked: Arc<Notify>,
        ending: Ending,
        clock: RecordingClock,
    }

    impl ScriptedHandle {
        fn new(clock: &RecordingClock, ending: Ending) -> (Control, Self) {
            let (tx, rx) = oneshot::channel();
            let parked = Arc::new(Notify::new());
            let control = Control { request: tx, parked: Arc::clone(&parked) };
            (control, Self { request: Some(rx), parked, ending, clock: clock.clone() })
        }

        async fn requested(&mut self) -> ServeShutdownRequest {
            // Polled by the lifetime owner's select: from here it is waiting on this operation.
            self.parked.notify_one();
            match self.request.take() {
                Some(rx) => match rx.await {
                    Ok(request) => request,
                    Err(_) => std::future::pending().await,
                },
                None => std::future::pending().await,
            }
        }

        async fn shutdown(self) -> Result<(), CliError> {
            match self.ending {
                Ending::Immediately => Ok(()),
                Ending::AfterBoundArmed => {
                    self.clock.wait_armed().await;
                    Ok(())
                }
                Ending::Never => std::future::pending().await,
            }
        }
    }

    /// An operator SIGINT on a healthy serve is the normal graceful shutdown: exit status 0 and no
    /// fail-stop outer bound armed. The lifetime is held pending through an interval first, so the
    /// test also covers the wait: no fail-stop request arrives, logical time passes well beyond the
    /// outer bound, and during the wait nothing arms a timer and the owner does not end (D30,
    /// the two CLI-owned verdicts of `a_repaired_shared_network_loss_never_ends_serve`).
    /// CONTRACT_SHAPE: bounded-change.
    #[tokio::test]
    async fn an_operator_interrupt_stops_a_healthy_serve_with_status_zero() {
        let clock = RecordingClock::new();
        let (signals, driver) = driven_signals();
        let (control, handle) = ScriptedHandle::new(&clock, Ending::Immediately);
        let lifetime = tokio::spawn(
            ServeLifetime::new(signals, Arc::new(clock.clone())).run_with(
                handle,
                ScriptedHandle::requested,
                ScriptedHandle::shutdown,
            ),
        );

        // The owner is parked on its select (it has polled the handle's request operation).
        tokio::time::timeout(OBSERVATION_BOUND, control.parked.notified())
            .await
            .expect("the lifetime owner parks waiting for a request or a signal");

        // The wait: logical time passes well past the fail-stop outer bound and the owner is
        // scheduled repeatedly; with no request and no signal it keeps serving and arms nothing.
        clock.advance(FAIL_STOP_OUTER_BOUND * 3);
        for _ in 0..32 {
            tokio::task::yield_now().await;
        }
        assert!(clock.armed().is_empty(), "a lifetime that is waiting arms no fail-stop outer bound");
        assert!(!lifetime.is_finished(), "with no request and no signal the lifetime keeps serving");
        assert_eq!(driver.consumed(), 0, "no signal was delivered, so none was consumed");

        // Only now the operator interrupts.
        driver.deliver(ServeSignal::Interrupt);
        let exit = tokio::time::timeout(OBSERVATION_BOUND, lifetime)
            .await
            .expect("the lifetime ends once the operator interrupts")
            .expect("the lifetime task joins")
            .expect("a graceful stop is Ok");

        assert!(
            matches!(exit, ServeExit::Stopped { signal: ServeSignal::Interrupt }),
            "an operator SIGINT ends a healthy serve lifetime as Stopped(Interrupt): {exit:?}"
        );
        assert_eq!(exit.exit_code(), 0, "a healthy SIGINT shutdown exits with status 0");
        assert!(clock.armed().is_empty(), "a healthy SIGINT shutdown arms no fail-stop outer bound");
        assert_eq!(driver.consumed(), 1, "the one SIGINT delivered after the wait was consumed");
        drop(control);
    }

    /// The internal fail-stop request wins over an operator signal that is ready at the same poll,
    /// arms the ten-second outer bound once, drains, and maps to exit status 1.
    /// CONTRACT_SHAPE: bounded-change.
    #[tokio::test]
    async fn a_shared_network_fail_stop_wins_over_a_ready_interrupt_and_exits_status_one() {
        let clock = RecordingClock::new();
        let (signals, driver) = driven_signals();
        let (control, handle) = ScriptedHandle::new(&clock, Ending::AfterBoundArmed);
        control.request.send(ip_rules_request()).expect("the handle is alive");
        driver.deliver(ServeSignal::Interrupt);

        let exit = tokio::time::timeout(
            OBSERVATION_BOUND,
            ServeLifetime::new(signals, Arc::new(clock.clone())).run_with(
                handle,
                ScriptedHandle::requested,
                ScriptedHandle::shutdown,
            ),
        )
        .await
        .expect("the lifetime ends")
        .expect("a fail-stop is never Err");

        match &exit {
            ServeExit::SharedGuestNetworkFailStop { request, cleanup } => {
                assert_eq!(request, &ip_rules_request(), "the delivered request is the outcome's");
                assert_eq!(*cleanup, FailStopCleanup::DrainedBeforeExit, "an unobstructed shutdown drains");
            }
            other => panic!("the internal request must win over the ready SIGINT: {other:?}"),
        }
        assert_eq!(driver.consumed(), 0, "the SIGINT ready at the same poll was never consumed");
        assert_eq!(clock.armed(), vec![FAIL_STOP_OUTER_BOUND], "exactly the ten-second bound is armed");
        assert_eq!(exit.exit_code(), 1, "a shared-network fail-stop maps to exit status 1");
    }

    /// When the ten-second outer bound elapses on the injected clock before shutdown completes,
    /// the lifetime stops waiting, reports the abandonment, and still maps to exit status 1.
    /// CONTRACT_SHAPE: bounded-change.
    #[tokio::test]
    async fn a_shared_network_fail_stop_shutdown_is_abandoned_when_the_ten_second_bound_elapses() {
        let clock = RecordingClock::new();
        let (signals, _driver) = driven_signals();
        let (control, handle) = ScriptedHandle::new(&clock, Ending::Never);
        let lifetime = tokio::spawn(
            ServeLifetime::new(signals, Arc::new(clock.clone())).run_with(
                handle,
                ScriptedHandle::requested,
                ScriptedHandle::shutdown,
            ),
        );
        control.request.send(ip_rules_request()).expect("the handle is alive");

        tokio::time::timeout(OBSERVATION_BOUND, clock.wait_armed())
            .await
            .expect("the lifetime arms the outer bound when shutdown starts");
        assert_eq!(clock.armed(), vec![FAIL_STOP_OUTER_BOUND]);
        clock.advance(FAIL_STOP_OUTER_BOUND);

        let exit = tokio::time::timeout(OBSERVATION_BOUND, lifetime)
            .await
            .expect("the lifetime ends once the bound elapses")
            .expect("the lifetime task joins")
            .expect("a fail-stop is never Err");
        assert!(
            matches!(
                exit,
                ServeExit::SharedGuestNetworkFailStop { cleanup: FailStopCleanup::AbandonedAtExit, .. }
            ),
            "shutdown is abandoned when ten seconds elapse on the injected clock: {exit:?}"
        );
        assert_eq!(exit.exit_code(), 1, "an abandoned fail-stop shutdown still maps to exit status 1");
    }
}
```

Withheld-stimulus RED, to be shown once per test at the first DELIVER paste (SC6; shown, not retained): (interrupt) deliver the SIGINT before the wait, so `!lifetime.is_finished()` fails; and a one-off production mutation that arms `clock.sleep(FAIL_STOP_OUTER_BOUND)` in the select while waiting, so `clock.armed().is_empty()` fails, reverted; (fail-stop wins) send no request, so the lifetime ends `Stopped(Interrupt)` and the `match` panics; (abandoned) never `advance`, so the lifetime does not end and the `timeout` expect fails.

Placement: the crate default host_pure. Removed from the earlier spec: `a_fail_stop_shutdown_that_ends_with_a_typed_error_is_still_drained_before_exit` (no source twin, covers no baseline assertion: new scope), with its `Ending::TypedErrorAfterBoundArmed` and the `ServerShutdownError` / `MtlsInterceptOwnerShutdownError` imports.

### Spec-only: scripted tunnel tests (`acceptance/tunnel_cli_surface.rs`, slices 03 and 09)

Four tests. `a_scripted_tunnel_refusal_prints_nothing_to_stdout` belongs to **slice 03** and is GREEN on arrival (it needs only `Answer::Json`, which slice 02 lands). The other three, `end_of_stdin_is_sent_to_the_connection_as_half_close`, `a_silent_stdin_does_not_stall_what_the_connection_sends_to_stdout` and `a_scripted_upgrade_then_drop_maps_to_connection_lost`, belong to **slice 09** (they need the A1 upgrade route). Slice 09 therefore adds three CLI-S tunnel tests. All four are unverified-compile for the same reason as the lifetime tests: `ScriptedControlPlane`, `Answer`, `UpgradeScript` and `TunnelFrame` imports are written against the pinned shapes, not a compiler.

The tunnel route is `GET /v1/workloads/:id/tunnel?port=<n>` with the upgrade token (`http_client.rs:299-327`). Bodies use the helper shape pinned in "Test-support shapes". They carry the file's existing host_pure placement and run in the default lane.

```rust
const BOUND: Duration = Duration::from_secs(30);

fn tunnel_args(plane: &ScriptedControlPlane) -> TunnelArgs {
    TunnelArgs {
        workload: WorkloadId::new("herdr-box").expect("valid id"),
        port: ListenPort::new(22).expect("non-zero port"),
        alloc: None,
        config_path: plane.config_path(),
    }
}

/// A scripted refusal prints nothing to stdout and carries the server's typed message verbatim.
/// CONTRACT_SHAPE: bounded-change (one scripted answer; stdout is the observed surface).
#[tokio::test]
async fn a_scripted_tunnel_refusal_prints_nothing_to_stdout() {
    for (status, error, message) in [
        (404_u16, "not_found", "no workload herdr-box; declared services: web"),
        (409, "tunnel_port_not_declared", "port 22 is not declared; declared ports: 8080"),
    ] {
        let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
        plane.on(
            "GET",
            "/v1/workloads/:id/tunnel",
            Answer::Json {
                status,
                body: format!(r#"{{"error":"{error}","message":"{message}","field":null}}"#),
            },
        );
        let (_stdin_peer, stdin) = tokio::io::duplex(64);
        let (stdout, mut stdout_peer) = tokio::io::duplex(1024);

        let result = tokio::time::timeout(BOUND, tunnel(tunnel_args(&plane), stdin, stdout))
            .await
            .expect("the tunnel ends");

        match result {
            Err(CliError::Tunnel { source: TunnelCliError::Refused { status: got, body } }) => {
                assert_eq!(got, status);
                assert_eq!(body.message, message, "the server's message is carried verbatim");
            }
            other => panic!("expected a refusal before 101 for {status}, got {other:?}"),
        }
        let mut printed = Vec::new();
        stdout_peer.read_to_end(&mut printed).await.expect("stdout closes");
        assert!(printed.is_empty(), "a refusal prints nothing to stdout: {printed:?}");
    }
}

/// A2: end of stdin reaches the connection as one `HALF_CLOSE` after the data.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test]
async fn end_of_stdin_is_sent_to_the_connection_as_half_close() {
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    plane.on(
        "GET",
        "/v1/workloads/:id/tunnel",
        Answer::Upgrade(UpgradeScript::EndAfterHalfClose { end: TunnelEnd::Completed }),
    );
    let (stdout, mut stdout_peer) = tokio::io::duplex(1024);

    let result = tokio::time::timeout(BOUND, tunnel(tunnel_args(&plane), &b"hello"[..], stdout))
        .await
        .expect("the session ends");

    assert!(result.is_ok(), "the session ends END(Completed): {result:?}");
    assert_eq!(
        plane.client_tunnel_frames(),
        vec![TunnelFrame::Data(Bytes::from_static(b"hello")), TunnelFrame::HalfClose],
        "stdin's bytes, then exactly one HALF_CLOSE at end of input"
    );
    let mut printed = Vec::new();
    stdout_peer.read_to_end(&mut printed).await.expect("stdout closes");
    assert!(printed.is_empty());
}

/// A2: the two directions are independent: a stdin that never yields does not stall what the
/// connection sends to stdout.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test]
async fn a_silent_stdin_does_not_stall_what_the_connection_sends_to_stdout() {
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    plane.on(
        "GET",
        "/v1/workloads/:id/tunnel",
        Answer::Upgrade(UpgradeScript::SendThenEnd {
            frames: vec![TunnelFrame::Data(Bytes::from_static(b"banner\n"))],
            end: TunnelEnd::Completed,
        }),
    );
    let (_stdin_peer, stdin) = tokio::io::duplex(64); // never written, never closed
    let (stdout, mut stdout_peer) = tokio::io::duplex(1024);

    let result = tokio::time::timeout(BOUND, tunnel(tunnel_args(&plane), stdin, stdout))
        .await
        .expect("the session ends although stdin is silent");

    assert!(result.is_ok(), "the session ends END(Completed): {result:?}");
    let mut printed = Vec::new();
    stdout_peer.read_to_end(&mut printed).await.expect("stdout closes");
    assert_eq!(printed, b"banner\n", "the connection's bytes reach stdout verbatim");
}

/// A1: a connection that ends after 101 with no `END` is a lost connection, not a clean ending.
/// CONTRACT_SHAPE: bounded-change.
#[tokio::test]
async fn a_scripted_upgrade_then_drop_maps_to_connection_lost() {
    let plane = ScriptedControlPlane::start(TrustCa::Matching).await;
    plane.on("GET", "/v1/workloads/:id/tunnel", Answer::Upgrade(UpgradeScript::DropAfter101));
    let (_stdin_peer, stdin) = tokio::io::duplex(64);
    let (stdout, mut stdout_peer) = tokio::io::duplex(1024);

    let result = tokio::time::timeout(BOUND, tunnel(tunnel_args(&plane), stdin, stdout))
        .await
        .expect("the session ends");

    assert!(
        matches!(result, Err(CliError::Tunnel { source: TunnelCliError::ConnectionLost })),
        "a drop with no END is ConnectionLost: {result:?}"
    );
    let mut printed = Vec::new();
    stdout_peer.read_to_end(&mut printed).await.expect("stdout closes");
    assert!(printed.is_empty());
}
```

`TunnelFrame` derives `Debug, Clone, PartialEq, Eq` (`tunnel/wire.rs:12`), so the `assert_eq!` compiles as written. A2's "stdout empty" in the half-close test is an assertion about the scripted answer, which sends only `END`.

### Spec-only: `placement_lint.rs` end shape (slice 10)

This is the full `#[cfg(test)] mod tests` of the end shape: the three allowlist-only tests and `LISTED` are gone; `scan` takes no allowlist; `scan_cli_sources(&sources)` takes no allowlist; the two rewritten tests assert the stricter outcomes of OQ-8. Tests that already passed `&[]` are listed verbatim minus the argument. **The acceptance designer places this module** (the crafter never writes or edits a test body); the crafter makes only the production change in the same file (remove the `allowlist` parameter of `scan_cli_sources`, the `CLI_SERVER_BOOT_ALLOWLIST` const, the `stale-cli-server-boot-allowlist` rule with both emit sites, the `listed` binding and the module-doc bullet). The two halves are one commit: see "DELIVER ownership split" for the compile ordering. The end shape lands in step 10-a only; no earlier slice touches this module. Status: unverified-compile against the post-deletion production code (it has been read against today's helper names `scan_cli_sources`, `read_rust_sources`, `CLI_TESTS_DIR`, which OQ-8 keeps).

```rust
#[cfg(test)]
mod tests {
    use super::*;

    const UNLISTED: &str = "crates/overdrive-cli/tests/integration/unlisted.rs";

    const BOOTS: &str = "async fn t() { let _ = run_server(config, adapters).await; }";
    const SCRIPTED: &str = "// boots nothing; run_server is only named here\n\
        /// `serve_fixture` in a doc comment\n\
        mod serve_fixture;\n\
        async fn t() { let reason = \"run_server\"; scripted_control_plane().await; }";

    fn scan(files: &[(&str, &str)]) -> Vec<String> {
        let sources: Vec<(String, String)> =
            files.iter().map(|(path, source)| ((*path).to_owned(), (*source).to_owned())).collect();
        scan_cli_sources(&sources).expect("sources tokenize")
    }

    #[test]
    fn a_file_that_starts_the_server_is_reported_with_the_rule_and_remedy() {
        let findings = scan(&[(UNLISTED, BOOTS)]);

        assert_eq!(findings.len(), 1, "{findings:?}");
        assert!(findings[0].starts_with(&format!("cli-test-starts-server {UNLISTED} ")));
        assert!(findings[0].contains("tests/conformance"));
    }

    #[test]
    fn every_server_boot_surface_is_detected() {
        for boot in [
            "async fn t() { run_server(config, adapters).await; }",
            "async fn t() { serve::run(args).await; }",
            "async fn t() { run_with_adapters(args, fs, build).await; }",
            "use overdrive_control_plane::ServerConfig;\nfn c() { ServerConfig::new(); }",
        ] {
            assert_eq!(scan(&[(UNLISTED, boot)]).len(), 1, "{boot}");
        }
    }

    #[test]
    fn a_file_that_reaches_the_boot_through_a_support_module_is_reported() {
        let support = "crates/overdrive-cli/tests/integration/lane_support.rs";
        let user = "use super::lane_support::Lane;\nasync fn t() { Lane::boot().await; }";

        let findings = scan(&[(support, BOOTS), (UNLISTED, user)]);

        assert_eq!(findings.len(), 2, "{findings:?}");
        assert!(findings.iter().any(|f| f.starts_with(&format!("cli-test-starts-server {support} "))));
        assert!(findings.iter().any(|f| f.starts_with(&format!("cli-test-starts-server {UNLISTED} "))));
    }

    #[test]
    fn a_module_named_like_a_test_but_not_a_support_module_is_not_a_boot_surface() {
        let booting = "crates/overdrive-cli/tests/integration/deploy.rs";
        let user =
            "use overdrive_cli::commands::deploy::deploy;\nasync fn t() { deploy(a).await; }";

        let findings = scan(&[(booting, BOOTS), (UNLISTED, user)]);

        assert_eq!(findings.len(), 1, "{findings:?}");
        assert!(findings[0].starts_with(&format!("cli-test-starts-server {booting} ")));
        assert!(!findings.iter().any(|f| f.contains(UNLISTED)), "{findings:?}");
    }

    #[test]
    fn a_scripted_control_plane_comments_strings_and_a_module_declaration_pass() {
        assert_eq!(scan(&[(UNLISTED, SCRIPTED)]), Vec::<String>::new());
    }

    #[test]
    fn a_tls_stacks_own_server_config_is_not_the_servers() {
        let source = "use rustls::ServerConfig;\nfn c() { ServerConfig::builder(); }";

        assert_eq!(scan(&[(UNLISTED, source)]), Vec::<String>::new());
    }

    /// The standing guard: no file under `crates/overdrive-cli/tests` starts the server.
    ///
    /// Scope: this scans `crates/overdrive-cli/tests` only. The `#[cfg(test)]` modules of
    /// `crates/overdrive-cli/src` are outside it by design: the refusals in `commands/serve.rs`
    /// call `run_with_adapters` over simulated ports and a builder that never builds, so they refuse
    /// before any server starts (OQ-7, A6). A test that boots a server from `src` is not caught by
    /// this lint and is rejected at review.
    #[test]
    fn the_workspace_cli_tests_hold_to_the_rule() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(CLI_TESTS_DIR);
        let mut sources = Vec::new();
        read_rust_sources(&dir, &mut sources).expect("the CLI's tests read");
        let sources: Vec<(String, String)> = sources
            .into_iter()
            .map(|(path, source)| {
                let relative = path
                    .split_once(CLI_TESTS_DIR)
                    .map_or_else(|| path.clone(), |(_, rest)| format!("{CLI_TESTS_DIR}{rest}"));
                (relative, source)
            })
            .collect();

        let findings = scan_cli_sources(&sources).expect("tokenizes");

        assert_eq!(findings, Vec::<String>::new());
    }
}
```

Before slice 10 the guard test passes only because the allowlist exempts the remaining files; this end shape is RED against any tree where a CLI test still boots the server, which is exactly its purpose (it reports one finding per CLI file that still boots the server, so it is RED on any tree before slice 09 completes).

### Slice 10 note: `kvm-tests = []` kept on `overdrive-cli`

The planned prune of `kvm-tests = []` from `crates/overdrive-cli/Cargo.toml` is reversed: the feature stays as a deliberate no-op that gates no CLI test. Live references pass `-p overdrive-cli --features integration-tests,kvm-tests` (`infra/metal/README.md`, `website/content/docs/how-to/run-verification-on-metal.mdx`, `.claude/rules/testing.md` twice, and the random-allocation-identity feature's roadmap commands), and `placement-lint` lists tests with `overdrive-cli/kvm-tests`; removing it would fail all of them with "does not contain this feature". The `integration-tests` forward and the unused dev-dependencies are still pruned. The stale comment in `crates/overdrive-init/Cargo.toml` that named the CLI's `kvm-tests` gate is corrected.

### Slice 10 review decisions

- **S-3:** helper-module propagation in the lint is kept. It flags users of a booting support module as well as the support file itself, which is harmless and stricter.
- **S-5:** `kvm-tests = []` is kept on `overdrive-cli` as a no-op, per the slice 10 note above.
- **S-2:** the `DirectHandlerInstance` methods are pre-existing harness surface and are not touched.
- **P-1:** the final conformance O-wall is 604.7 s with 138 tests, against a reference of 544.1 s with 43 tests: +11% for 3.2x the tests. One loaded sample included a failed attempt. The 34 s over slice 09 is attributed to that attempt and to host load.
- **B-H1:** the lint does not see a `#[path]` include of a file outside `crates/overdrive-cli/tests`, or a boot behind a differently named helper in another crate. This is a known limit of a token scan.
- **B-2:** the server-boot detector also flags `use ...::serve::{ServeArgs, run};`, `use ...::serve::{self, run};` and `use ...::serve as s;` with `s::run(...)`. A local `fn run`, `use other::run;` and `use other::{a, run};` are not flagged.
- **F3 / B-1:** `restart_orphan_terminal_row_is_byte_unchanged_after_reclamation` snapshots the settled row (`terminal.is_some()`), not the exit observer's first write; `failed_stop_orphan_terminal_row_is_byte_unchanged_after_reclamation` waits for the shim's `Stopped { by: Reconciler }` row.
- **S-1:** the nextest filter and override for the retired `s_02_*` tests are deleted.

### Derived: `vsock_density` at 3 VMs (slice 08)

The two source bodies (`vsock_density.rs:192`, `:269`) are re-pointed, not rewritten. Edit set for the acceptance designer: (1) `ATTACHMENTS = 64` becomes `3` and the 600 s bounds become the bound `vsock_walking_skeleton` carries; (2) `Lane` becomes `GuestWorld` (`kill_serve` becomes `GuestWorld::kill`, the next boot becomes `GuestWorld::reboot`); (3) placement becomes `profile = "nested"`; (4) assertions are kept as written: unique per-VM `workload_addr`, unique CIDs, each tag served once from `node_side_addr`, serve-down dial refused with no host-socket reach before and after `kill`, reboot reclaims every VM and re-places the CID set. A guard that the count is a distinct-path count: the first test asserts `distinct attachments == ATTACHMENTS` and `ATTACHMENTS >= 3` so shrinking it to 2 (a pair, which does not distinguish "unique" from "a pair") fails.

### Contract only: the `vsock-density` benchmark family (slice 08)

Pinned by DESIGN "OQ-5" and not restated. The observables DELIVER checks: `#[overdrive_bench(family = "vsock-density", substrate = native, arms = ["attachments"], replicates = 12, profile(name = "attachments-64", ...), metric(name = "first_deploy_to_last_round_trip_ns", unit = ns, ...), smoke(guest = "cgroup-default", profile = "nested-cohort"))]` on `fn vsock_density_attachments(rep: &mut Replicate) -> Result<(), ReplicateFailure>`; a replicate whose peer-served tag set is not exactly `tag(0..64)` over both TCP and UDP, or whose first-deploy-to-last-round-trip interval is not positive, returns `ReplicateFailure` (never zero-filled); a `benchmarks/catalogue.md` row with the five columns; per-replicate timeout 600 s; no baseline or gate. The metric name is pinned here because DESIGN left it open. The body is not authored in DISTILL (Proposal P3).

## Wave: DISTILL / [REF] Observables of the new CLI-S parts

Every CLI-S test that has no source twin, or whose source twin asserted a server fact instead of the CLI's, states here its scripted answer, its observable and its assertion, so each is falsifiable without a server. Scripted bodies are built by serialising the response type the client decodes (never hand-spelled JSON), so the wire shape is the type's own. `plane` is the `ScriptedControlPlane` of "Test-support shapes"; `plane.requests()` is its request log. Each test is shown RED once with its stimulus withheld (SC6).

| New CLI-S part | Scripted answer | Observable | Assertion | Falsified by (the withheld or mutated stimulus) |
|---|---|---|---|---|
| `service_kind_vm_workloads::detached_service_deploy_with_vm_driver_reports_accepted_and_workload_id` | `POST /v1/workloads` answers 200 with a `SubmitWorkloadResponse { workload_id: "vm-service", spec_digest: <64 `a`>, outcome: Inserted, vip: None }` | `output.workload_id`; `render::workload_submit_accepted(&output)`; `plane.requests()` | the log holds exactly one request, `POST /v1/workloads`, whose body decodes as `SubmitWorkloadRequest` with `SubmitSpecInput::Service` whose driver is the VM arm carrying the spec's command, args, kernel and rootfs (the CLI-boundary form of "the VM driver is preserved"; the store read is the CP part); `output.workload_id == "vm-service"`; the render contains `Accepted.` | answering 500 (the deploy fails); a CLI that drops the driver arm (the decoded driver is not `Vm`) |
| `cluster_and_node_commands::cluster_status_renders_typed_output_from_scripted_cluster_info` | `GET /v1/cluster/info` answers 200 with the cluster-status body the client decodes, carrying mode `single`, region `scripted-region-7` (not the default `local`), reconcilers `["noop-heartbeat", "scripted-reconciler"]`, broker `{ queued: 3, cancelled: 2, dispatched: 5 }` | `ClusterStatusOutput`; `plane.requests()` | exactly one request `GET /v1/cluster/info`; every field of the output equals the scripted value, including the three broker counters (distinct values, so a swap of two fails) | a CLI that hard-codes region `local` (the scripted region is deliberately not the default); an empty log (no request issued) |
| `deploy_udp_walking_skeleton::deploy_udp_service_renders_accepted_with_workload_id` | `POST /v1/workloads` answers 200 with a `SubmitWorkloadResponse { workload_id: "dns-resolver", outcome: Inserted, .. }` | `output.workload_id`; the accepted render; `plane.requests()` | exactly one `POST /v1/workloads`; its body decodes to `SubmitSpecInput::Service` with exactly one listener, UDP on 5353, and no TCP listener (the CLI-boundary form of "the request carries proto UDP"); `workload_id == "dns-resolver"`; the render contains `Accepted.` | a spec converted with TCP (the listener assertion fails); no request issued |
| `public_ingress_gateway::route_deploy_on_a_gateway_disabled_node_maps_409_to_http_status_in_both_stream_modes` | the Route submit path the client uses (`ApiClient::submit_route`'s) answers 409 with `ErrorBody { error: "gateway_disabled", message: "public ingress gateway is disabled", field: None }` | `deploy_resource(args, false)` and `deploy_resource(args, true)` for the valid Route spec; `plane.requests()` | both return `Err(CliError::HttpStatus { status: 409, body })` with `body.error`, `body.message` as scripted and `body.field == None`; the log holds one request per mode, both to the Route path (the stream flag does not change the Route lane) | answering 200 (the deploy succeeds); a CLI that maps 409 to `Transport`; a stream mode that issues no request |
| `public_ingress_gateway::a_scripted_status_500_maps_to_http_status` | `GET /v1/gateway/status` answers 500 with `ErrorBody { error: "gateway_status_read", message: "gateway status could not be read", field: None }` | `ApiClient::gateway_status()`; `plane.requests()` | `Err(CliError::HttpStatus { status: 500, body })` with `body.error == "gateway_status_read"`; exactly one `GET /v1/gateway/status` | answering 200 with a valid status body (an `Ok`); an empty log |
| `render_workload_describe::workload_describe_names_each_vm_boot_failure_cause` | none (pure render over constructed snapshots) | `render::workload_describe` of a one-row snapshot per cause | eight rows, one per cause, each `(reason, detail)`: `VmRootfsNotFound`, `VmHypervisorAbsent`, `VmBootDeadlineExceeded`, `VmGuestExitUnreported`, `VmKernelFormatUnsupported`, `VmConfinementUnavailable { control: UidDrop }` (label `VM confinement control uid_drop unavailable: {detail}`), `DriverInternalError` for the unclassified start failure with its verbatim cause, `DriverInternalError` for the absent VM capability. For each row the render contains `reason.human_readable()` and the verbatim `detail` unless the label already contains it; the integrity guard of the oracle (`assert_named_cause_is_rendered`, source `:398`) is carried: the detail must not already contain the label, or the row proves nothing. The table length is asserted to be 8, so dropping a row fails | a render that prints only the detail (the label assertion fails for every row); deleting a row (the length assertion fails) |
| `tunnel_cli_surface::a_scripted_tunnel_refusal_prints_nothing_to_stdout` (authored above, slice 03) | scripted 404 and 409 `ErrorBody`s | `tunnel(..)` result and the stdout duplex | `Err(CliError::Tunnel { Refused { status, body } })` with the message verbatim; stdout empty | answering a 101 upgrade (no refusal) |
| the three slice-09 tunnel tests (authored above) | `UpgradeScript::{EndAfterHalfClose, SendThenEnd, DropAfter101}` | `plane.client_tunnel_frames()`, stdout duplex, `tunnel(..)` result | as their bodies assert | as stated in their doc comments |

## Wave: DISTILL / [REF] Test-support shapes (pinned for DELIVER)

Test-support only; no production API. `tests/conformance` shapes extend what DESIGN pinned (`GuestWorld::{boot, kill, reboot, shutdown}`, `assert_kvm_substrate()` contract, `PublicApi::{alloc_status, restart_workload}`, `UpgradeClient`/`TunnelSession`); the rest are DISTILL's.

**`tests/conformance/src/lib.rs`, `PublicApi` (slice 01).**

```rust
/// `GET /v1/allocs?job=<job>` decoded; `None` on a transport error, a non-success status or a
/// decode failure (the same total shape as the private `first_row` it replaces).
pub async fn alloc_status(&self, job: &str) -> Option<AllocStatusResponse>;
// NOTE (shape): `Option`, not `Result`. `None` conflates a transport error, a non-success status and a
// decode failure with "no rows yet"; the type carries no reason. A caller that asserts a row must
// `expect` with a message naming the job, and a poller must bound its loop by a deadline and report
// the last `None` it saw. This is the total shape of the private `first_row` it replaces, kept so the
// move changes no behaviour.
/// `POST /v1/workloads/<id>/restart` with an empty JSON body; the raw response, no assertion.
/// Callers assert (the gateway world keeps its own `is_success` assertion; `RouteNode::restart` wraps it in `Reply`).
pub async fn restart_workload(&self, id: &str) -> reqwest::Response;
```

**`tests/conformance/src/guest_world.rs` (slice 01).** The boot is factored out of `VmLifecycleWorld::boot` into one fn both worlds call.

```rust
pub struct GuestWorld { /* root tempdir on the staging filesystem, ServerHandle, config and data dirs, AdapterAdjust, CleanupObservation, PublicApi */ }
/// An adjustment applied to the host adapters at every boot of one world. `Arc<dyn Fn>`, not `FnOnce`:
/// `reboot` applies it again to the replacement server's adapters.
pub type AdapterAdjust = Arc<dyn Fn(NodeAdapters) -> NodeAdapters + Send + Sync>;
pub struct BootOptions {
    /// Node configuration file body written to `<root>/node.toml` and applied through `load_node_config` (None = none).
    pub node_file: Option<String>,
    /// Receives the host adapters; may replace `vm.vmm` / `vm.beacon` (the doubles of `vm_stop_restart_and_vmm_death`).
    /// The world keeps it and applies it again on every `reboot`.
    pub adapters: Option<AdapterAdjust>,
}
impl GuestWorld {
    /// Calls `assert_kvm_substrate()` and `expect_forwarder_module()` first, so a moved test cannot pass without a guest.
    /// Refuses a current-thread runtime: the world's `Drop` shuts the server down on a helper thread while the test
    /// thread waits, and the server's tasks live on the test runtime (tests use `flavor = "multi_thread"`).
    /// No `TraceHistory` parameter: the world installs no collector and reads none.
    pub async fn boot() -> Self;
    pub async fn boot_with(options: BootOptions) -> Self;
    pub fn public_api(&self) -> &PublicApi;
    pub fn data_dir(&self) -> &Path;
    /// `ServerHandle::kill_for_test` on the running handle; the retained dirs are untouched. Returns the
    /// `AbruptServerResidue` report (its `gateway` stage report), never discarded. Only under `integration-tests`.
    pub async fn kill(&mut self) -> AbruptServerResidue;
    /// `run_server` again over the retained data and config dirs (after `kill` or `shutdown`).
    pub async fn reboot(&mut self);
    /// Graceful `ServerHandle::shutdown(deadline)`; the typed result as text.
    pub async fn shutdown(&mut self) -> Result<(), String>;
    /// `shutdown` if running, then `CleanupObservation` restored; the shutdown result.
    pub async fn tear_down(self) -> Result<(), String>;
}
// `PublicApi::try_alloc_status(&self, job: &str) -> Result<AllocStatusResponse, String>` (cause as text:
// transport, `HTTP <status>: <body>`, or decode); `alloc_status` is `try_alloc_status(..).ok()`.
```

**`tests/conformance/src/guest_lane.rs` (slice 01).** `GuestWorld` plus what a guest-program test needs; `pub`, used by `guest_public_dns` and `nested_virtualization_guest`.

```rust
/// A submission the server refused: the HTTP status and the response body.
pub struct Refusal { pub status: u16, pub body: String }   // Debug, Clone, Display ("HTTP <status>: <body>")
pub struct GuestLane { /* GuestWorld, GuestKit, GuestImage, console capture */ }
impl GuestLane {
    pub async fn boot(name: &str) -> Self;
    pub async fn boot_with_node_file(name: &str, node_file: Option<&str>) -> Self;
    pub async fn deploy_job(&self, id: &str, args: &[&str]) -> String;
    pub async fn try_deploy_nested_job(&self, id: &str, args: &[&str]) -> Result<String, Refusal>;
    /// Polls `PublicApi::try_alloc_status` until `done` holds; on timeout panics with the last rows AND the last
    /// status-request failure (a request failure is not reported as "no rows").
    pub async fn wait_rows(&self, id: &str, bound: Duration, what: &str,
                           done: impl Fn(&[AllocStatusRowBody]) -> bool) -> Vec<AllocStatusRowBody>;
    pub async fn shutdown(self);
}
pub fn alloc_of(row: &AllocStatusRowBody) -> AllocationId;
pub fn console_of(alloc: &AllocationId) -> String;   // live console, or what the capture retained
```
The run-directory root `VM_RUN_ROOT` is one `pub(crate)` const in `guest_world.rs`; `guest_lane.rs` and `vm_lifecycle.rs` import it.

**`tests/conformance/src/vm_job.rs` (slice 05).** The VM job submit and the first-row pollers every VM scenario file shares, as `impl PublicApi`. One poller, thin wrappers; a scenario file carries no poller of its own.

```rust
pub struct RowPoll { pub reached: bool, pub last: AllocStatusResponse, pub observed: Vec<AllocStateWire> }
impl PublicApi {
    /// Submits one single-replica VM Job through the public API (asserts `inserted`); returns the id.
    pub async fn deploy_vm_job(&self, id: &str, command: &str, kernel: &Path, rootfs: &Path) -> String;
    /// One read of the rows; a failed read panics naming the cause (`try_alloc_status` underneath).
    pub async fn describe_once(&self, workload_id: &str) -> AllocStatusResponse;
    /// The one poller: the first row until `wanted` accepts it or `max_wait` expires. Never panics on a timeout.
    pub async fn poll_first_row(&self, workload_id: &str, max_wait: Duration, interval: Duration,
                                wanted: impl Fn(&AllocStatusRowBody) -> bool + Send) -> RowPoll;
    /// Asserting wrapper (500 ms interval). Fails at once when `wanted` is not terminal and the first row
    /// is: an allocation never leaves `Terminated`/`Failed`, so waiting out `max_wait` only delays the verdict.
    pub async fn poll_until_state(&self, workload_id: &str, wanted: AllocStateWire, max_wait: Duration) -> RowPoll;
    pub async fn poll_until_running(..) -> AllocStatusResponse;      // poll_until_state(Running)
    pub async fn poll_until_terminated(..) -> AllocStatusResponse;   // poll_until_state(Terminated), state alone
    pub async fn poll_until_failed_recording_states(..) -> (AllocStatusResponse, Vec<AllocStateWire>);
    /// Terminal state AND `terminal.is_some()` (100 ms interval); `None` on a timeout.
    pub async fn try_poll_until_terminal(..) -> Option<AllocStatusResponse>;
    pub async fn poll_until_terminal(..) -> AllocStatusResponse;     // the same, panicking on a timeout
}
```

**`crates/overdrive-testing` (slice 05).** `vm_fixture` adds `with_mounted_rootfs_copy(tmp, fixture, edit) -> PathBuf` (the one loopback-mount plumbing; the mount is released by a drop guard, so a panic inside `edit` leaves neither a mount nor a loop device), `install_guest_binary(host_bin, dest)` and `build_exit_code_binary(tmp, code)`. `stage_rootfs_with_extra_binary` is `with_mounted_rootfs_copy` plus `install_guest_binary` (the plural stager had no caller and is gone). `vmm_process` keeps its readers; `find_cloud_hypervisor_pid` is the pid locator for a test that runs in a guest of its own with one VM.

**Teardown decision (accepted under the user's approval of everything, 2026-12-29).** `TeardownBound`'s hang bound is not promoted and has no conformance equivalent. A body that panics or hangs is bounded by `GuestWorld::Drop` (a graceful `ServerHandle::shutdown` with a 5 s deadline, run on a helper thread), by the disposable guest (its scopes and processes die with it), and, when the shutdown itself hangs, by nextest's terminate-after (10 x 60 s) as the backstop. Verified on Metal: with the crash test forced to panic right after `submit_workload`, the unwind returned in 3.5 s inside the guest.

**Crash test composition (M4).** `a_serve_crash_just_after_the_vmm_is_spawned_leaves_nothing_outside_a_scope_boot_reclaims` now boots over the production host dataplane (`NodeAdapters::host`), where the CLI source used `DataplaneChoice::Sim`. That is more production-faithful; it passed GREEN on Metal.

**Transitional duplicate (S-1).** `ConsoleCapture`, `alloc_of` and `console_of` exist twice until slice 09: in `tests/conformance/src/guest_lane.rs` and in the CLI's `integration/vsock_support.rs`. Slice 09 deletes `vsock_support.rs` (see its deletion obligation); no third copy is made.

**`tests/conformance/src/tunnel_client.rs` (slice 09).** As DESIGN pins it: `UpgradeClient::from_trust_config(&Path) -> Result<Self, String>`; `open(&self, workload: &str, port: u16, alloc: Option<&AllocationId>) -> Result<TunnelSession, Refusal>` with `Refusal { status: u16, body: ErrorBody }`; `TunnelSession` splits into a writer (`send_data(&[u8])` chunked at 64 KiB, `half_close()`) and a reader whose `next()` yields `Option<TunnelFrame>` with EOF-without-`END` distinct from `END`; dropping the session is the vanished operator. DISTILL adds only the reader's method name and keeps DESIGN's `Option` shape: `pub async fn next_frame(&mut self) -> Option<TunnelFrame>`. `None` is end of stream with no `END` frame; an `END` is `Some(TunnelFrame::End(..))`, so the two are distinct. A transport or decode failure is not a third return value: the test-support method panics naming the error and the bytes read, which fails the calling test. (Stated, so no `Result` shape is inferred from the earlier draft.)

**`tests/conformance/src/{wire_capture.rs, guest_stack.rs}` (slice 08, slice 09).** Moves, unmodified, of the definitions in `guest_stack_mtls_egress.rs:451-1065` and `vsock_support.rs`; no new public shape. The guards (`EphemeralRangeGuard`, `UplinkGuard`, `PacketCapture`, `ConsoleCapture`, `V6SpiffeVerifier`) keep their shapes except that `UplinkGuard::positive_control` takes `&self` (the leased address is no longer a constant); `UplinkGuard` is built on `overdrive_testing::{netns::NetNs, cidr_lease::TestCidrLease}` and the typed `overdrive_netlink::Client` (veth, address, link up, netns move, delete), with one `rtnetlink` call for the metric-carrying default route that `Client` has no operation for. `tests/conformance` therefore depends on `overdrive-netlink` and `rtnetlink` (the earlier "no overdrive-netlink" wording concerned the real-nft test, which lives in the control plane). _Slice 08 review: the live AF_PACKET half of `wire_capture.rs` (`WireCapture`, `start`, `start_bound`, `capture_fd` and the socket helpers) had no caller and discarded frames, so it was deleted; the pure decoder and oracle functions that the four decoder tests call remain._

**`crates/overdrive-testing` (slice 05).**

```rust
// vm_fixture additions (bodies are the five CLI duplicates, unified)
pub fn stage_rootfs_with_extra_binary(staging: &Path, binary: &Path, guest_path: &str) -> io::Result<PathBuf>;
pub fn stage_rootfs_with_extra_binaries(staging: &Path, binaries: &[(&Path, &str)]) -> io::Result<PathBuf>;
pub fn build_spin_binary(out_dir: &Path) -> io::Result<PathBuf>;
pub fn build_static_binary(out_dir: &Path, name: &str, source: &str) -> io::Result<PathBuf>;
pub fn seal_packet_socket(/* as the CLI copies */);
pub const PACKET_SOCKET_SEAL_SETTLE: Duration;
// new module `vmm_process` (pure /proc readers, read-only universe)
pub fn proc_status_ids(pid: u32) -> io::Result<ProcStatusIds>;
pub fn proc_limit(pid: u32, name: &str) -> io::Result<ProcLimit>;
pub fn proc_cmdline_args(pid: u32) -> io::Result<Vec<String>>;
pub fn thread_seccomp_mode(pid: u32, tid: u32) -> io::Result<u8>;
pub fn thread_names(pid: u32) -> io::Result<BTreeMap<u32, String>>;
pub fn find_cloud_hypervisor_pid() -> Option<u32>;
pub fn hypervisor_argv_for_alloc(alloc: &str) -> Option<Vec<String>>;
pub fn vsock_cid(pid: u32) -> Option<u32>;
pub fn process_alive(pid: u32) -> bool;
pub async fn wait_process_gone(pid: u32, bound: Duration) -> bool;
pub fn no_cloud_hypervisor_process_running() -> bool;
```
The parameter and return types above are the contract; the exact signatures are the ones the five CLI copies already have, lifted verbatim (DELIVER lifts, does not redesign: where a copy differs, the version `vm_walking_skeleton.rs`/`vsock_support.rs` carries wins).

**`crates/overdrive-control-plane/tests/common/node_adapters.rs` (slice 03).**

```rust
pub struct VmPorts {
    pub vmm: Arc<dyn Vmm>,                  // replaces `vm.vmm`
    pub beacon: Arc<dyn BeaconIo + Send + Sync>, // replaces `vm.beacon`
}
/// Replaces both ports and sets `vm.capability` to `Required`.
pub fn node_adapters_with_vm(config: &ServerConfig, ports: VmPorts) -> NodeAdapters;
/// Applies the node file through the pub `load_node_config` over `test_config` (not the production
/// `ServerConfig` default), then `run_server` over `node_adapters`; panics when the file or the boot is refused.
pub async fn boot_with_node_file(body: &str) -> (ServerHandle, TempDir);
/// The enabled gateway's driven adapters: the custody codec over a hermetic `SimKek` (KEK id `overdrive-public-certified-key`), with the caller's client-mTLS factory and relay. The one copy the control-plane gateway fixtures compose (slice 04 review S-2).
pub fn gateway_adapters(client_mtls: Arc<dyn GatewayClientMtlsFactory>, relay: Arc<dyn GatewayRelay>) -> GatewayAdapters;
/// Writes `api-origin-chain.pem` (a leaf for `hostname`) and `api-origin-key.pem` (PKCS#8, mode 0600) under `dir`; returns `(chain, key)` (slice 04 review S-2).
pub fn write_public_key_files(dir: &Path, hostname: &str) -> (PathBuf, PathBuf);
/// HTTPS client trusting the CA of the `local` context of the trust triple under `operator_config_dir` (slice 02; the one copy the control-plane HTTP parts call). Negotiates HTTP/2.
pub fn client_trusting_the_trust_triple(operator_config_dir: &Path) -> reqwest::Client;
/// The same client restricted to HTTP/1.1 (the tunnel route answers an upgrade only to HTTP/1.1); shares the CA load.
pub fn http1_client_trusting_the_trust_triple(operator_config_dir: &Path) -> reqwest::Client;
```
`ServerConfig` here is the control plane's own type in a control-plane test file (the lint scans only `crates/overdrive-cli/tests`). The CP-local boot module, `crates/overdrive-control-plane/tests/common/node.rs` (`#[path]`-included into the integration binary only, `pub mod node`), calls `node_adapters_with_vm`; there is exactly one place that replaces `vm.vmm`/`vm.beacon`. Its shapes (slice 03 review F5):

```rust
pub const DRAIN_DEADLINE: Duration;
/// A booted node and the operator's HTTPS surface onto it, authenticated by the trust triple the boot wrote.
pub struct Node { pub handle: ServerHandle, /* client, base */ }
impl Node {
    pub async fn attach(handle: ServerHandle, operator_config_dir: &Path) -> Self;
    pub fn url(&self, path: &str) -> String;                       // `https://localhost:<port>` + path
    pub async fn shutdown(self) -> Result<(), ServerShutdownError>; // within DRAIN_DEADLINE
    pub async fn submit(&self, spec: SubmitSpecInput) -> reqwest::Response;
    pub async fn describe(&self, id: &str) -> AllocStatusResponse;
    pub async fn describe_response(&self, id: &str) -> reqwest::Response;
    pub async fn get(&self, path: &str) -> reqwest::Response;      // `GET` of `path` (leading `/`), as answered (slice 04 review S-1)
    pub async fn post_json<T: Serialize + Sync + ?Sized>(&self, path: &str, body: &T) -> reqwest::Response; // `POST` of `body` as JSON (slice 04 review S-1)
    pub async fn nodes(&self) -> NodeList;
    #[cfg(feature = "kvm-tests")] pub async fn stop(&self, id: &str) -> reqwest::Response;
}
/// `run_server` over `tmp/data` and `tmp/conf` (created), the node file applied over `test_config` (not the production default), `node_adapters_with_vm`.
pub async fn boot(tmp: &Path, node_file: &Path, vmm: Arc<dyn Vmm>, beacon: Arc<dyn BeaconIo + Send + Sync>) -> Node;
/// `POST /v1/workloads` of the Job; the submit must be accepted and acknowledge `id`.
pub async fn deploy_job(node: &Node, id: &str, spec: JobSpecInput, expectation: &str);
#[cfg(feature = "kvm-tests")] pub fn recording_vmm(guest_dials: bool) -> (Arc<dyn Vmm>, Arc<dyn BeaconIo + Send + Sync>, Arc<Mutex<Vec<String>>>);
#[cfg(feature = "kvm-tests")] pub fn vm_job(id: &str, nested: bool, fixture: &VmFixture) -> JobSpecInput;
```
`Booted` is not a shared shape: `node_configuration` and `operator_tunnel_refusals` each keep a private `Booted { node, tmp }`.

**Shared guests not adopted.** `shared_guest!` is not used for the moved control-plane modules; each test keeps one guest. `run_server` reclaims node-global state at boot (VM cgroup scopes, run directories), sweeps the shared nft table and binds fixed vsock ports (`node_configuration`'s 47201 to 47203), so tests sharing a guest could erase each other's state or collide; sharing needs a trial of its own, and the moved tests do not carry one.

**`crates/overdrive-cli/tests/common/scripted_control_plane.rs` (slice 02, extended in slice 09 by A1).** CLI-private, `#[path]`-included by `acceptance.rs` and `integration.rs`.

```rust
pub enum TrustCa { Matching, Mismatched }          // Mismatched: the trust triple pins a second CA minted by mint_ephemeral_ca
pub enum Answer {
    Json { status: u16, body: String },            // content-type application/json
    Ndjson { lines: Vec<String> },                 // 200, application/x-ndjson, one line per element, then a clean end
    NdjsonThenBreak { lines: Vec<String> },        // the same lines, then the connection fails (an io error ~100 ms after the lines, so they are flushed first)
    Upgrade(UpgradeScript),                        // HTTP/1 upgrade answered 101   (A1, slice 09)
}
pub enum UpgradeScript {                           // (A1, slice 09)
    SendThenEnd { frames: Vec<TunnelFrame>, end: TunnelEnd }, // after 101: write the frames, then END(end)
    EndAfterHalfClose { end: TunnelEnd },          // read client frames; on HALF_CLOSE write END(end)
    DropAfter101,                                  // close the connection with no END
}
pub struct RecordedRequest { pub method: String, pub path: String, pub body: Vec<u8> }
pub struct ScriptedControlPlane { /* loopback listener task, tempdir holding the trust triple, request log, upgrade frame log */ }
impl ScriptedControlPlane {
    pub async fn start(ca: TrustCa) -> Self;
    /// Registers (or replaces) the answer for `method` + `path`; a `:name` segment matches any one segment (nothing is captured).
    pub fn on(&self, method: &'static str, path: &'static str, answer: Answer) -> &Self;
    pub fn config_path(&self) -> PathBuf;          // <tempdir>/.overdrive/config
    pub fn requests(&self) -> Vec<RecordedRequest>; // every request served, in order
    pub fn client_tunnel_frames(&self) -> Vec<TunnelFrame>; // frames the upgrade route decoded from the client
}
// Drop aborts the listener; no real server state is read by any scripted test.

/// The 200 acknowledgement of `POST /v1/workloads`, serialised from `SubmitWorkloadResponse { outcome: Inserted, vip: None, .. }`.
pub fn submit_acknowledgement(workload_id: &str, spec_digest: &str) -> Answer;
/// Rewrites the `endpoint` of every context in the operator config at `config_path`, so the next handler call hits an address nobody listens on. The one copy; test files call it.
pub fn point_config_at(config_path: &Path, new_endpoint: &str);
```
Pinned constraints (DESIGN row): the TLS config comes from `load_server_tls_config(&mint_ephemeral_ca())`; the file never spells the identifier `ServerConfig` and names no boot token; the upgrade route goes through the same axum-server stack unless V6 forces a raw tokio-rustls listener (which takes the inferred config and spells no `ServerConfig` either). `placement-lint` on the helper is the check.

## Wave: DISTILL / [REF] Test placement

| Destination | Placement declaration | Gate |
|---|---|---|
| CLI-S files in `tests/{acceptance,integration}/` | `placement!(host_pure)` per module (the three scripted files already carry it) | the `integration-tests` file gate only where the file already has it; no `kvm-tests` |
| CLI-U modules in `src/` | the crate default `overdrive_test_default!(host_pure)` | `cfg(test)` only, one default lane for the probe module and its nested `node_file` module (no `integration-tests` gate; both run over Sim ports and a process-private tempdir) |
| Control plane | `#[overdrive_test(guest = "cgroup-default"[, profile = "nested-launch"])]` when the body calls `run_server` over `NodeAdapters::host`; `placement!(host_pure)` for an in-process handler test with no boot | `integration-tests`; `kvm-tests` kept where the source test had it |
| Host | `#[overdrive_test(guest = "cgroup-default", profile = ...)]` as `vsock_vmm_device.rs:701` | `kvm-tests` |
| Conformance | `#[overdrive_test(guest = "cgroup-default", profile = "<source profile>")]`, `volume_survives` keeps `volume-pool`, `vsock_density` uses `nested` | `integration-tests` only |
| Conformance lib (`wire_capture.rs`, `guest_stack.rs` test modules) | `overdrive_test_default!(host_pure)` in `tests/conformance/src/lib.rs` (to be added with the first lib test) | none |
| Guest placements | never `native_launcher` (SC3); `host_pure` only where the body has no node-global effect |

`placement-lint` recorded 0 findings on the working tree with the `serve.rs` modules (Metal runs `aa8815cce0471ad137a9a744`, and `be08feabd941e9f417dd4179` before the lane change; re-run, see "RED classification").

## Wave: DISTILL / [REF] DELIVER ownership split

The acceptance designer (`nw-acceptance-designer`) owns every test body, every move, split and rewrite of a test, and all test-support (`overdrive-testing`, `tests/conformance/src`, CP `tests/common`, `crates/overdrive-cli/tests/common`). The software crafter (`nw-software-crafter`) owns production code and config the design names: the Gap 1 `run_with` plus the Kill-path deletion, `xtask/src/placement_lint.rs` allowlist/rule deletions, the CLI `Cargo.toml` pruning and the nextest catch-all removal, the guidance text edits. The crafter never writes, completes or weakens an acceptance body (`testing.md` § "RED acceptance scaffolds and activation").

Cross-cutting rule (Proposal P5): per-slice deletions of **allowlist entries** and of **nextest module filters that name the moved files** ride with the designer's move commit, because they are the move's own test-selection data and the commit is green only with them (`the_workspace_cli_tests_hold_to_the_rule` and the `stale-cli-server-boot-allowlist` rule fail on an entry whose file is gone). The crafter's `placement_lint.rs` work is the end-shape deletion in slice 10.

| Slice | Step | Executor | Work |
|---|---|---|---|
| 01 | 01-a | designer | `PublicApi::{alloc_status, restart_workload}`; re-point `RouteNode::restart`, the gateway world's `restart_workload`, `VmLifecycleWorld`'s status parsing; factor the boot; `GuestWorld`; record O-wall before |
| 01 | 01-b | designer | move files 21, 23, 32; delete the sources, `mod` lines, 3 allowlist entries, matching nextest filters; per-binary `slow-timeout` for any new conformance binary whose bound exceeds the default; record O-wall after; each test RED with its stimulus withheld, then GREEN, on native Metal |
| 02 | 02-a | designer | `common/scripted_control_plane.rs` (JSON, NDJSON, second CA); re-point the three inline copies; convert files 1, 3, 4, 5, 11, 12; CP parts `submit_service_vm_driver_intent`, `submit_udp_service_intent`; delete sources/entries (33 → 27) |
| 02 | 02-b | designer | files 2, 6; CP `cluster_status_booted_registry`; (27 → 25) |
| 03 | 03-a | designer | `node_adapters_with_vm`, CP `boot_with_node_file` and the CP-local `boot`/`deploy_job`/`recording_vmm`/`vm_job` module; files 10 (delete only: the CLI-U test is already landed), 16, 24, 25, `guest_activation_bound`, `nested_virtualization_admission` (25 → 21: four allowlist entries; the two off-list files leave no entry) |
| 03 | 03-b | designer | files 7, 19, 20 incl. the CLI-S tunnel refusal test, GREEN on arrival (21 → 18) |
| 04 | 04-a | designer | file 8, the CONF `public_ingress_gateway.rs`, CP `gateway_status_wire.rs` (18 → 17) |
| 05 | 05-a | designer | promote `vm_fixture` additions and `vmm_process`; re-point `shared_staging_root` importers; relocate the CLI-only helpers into `vsock_support.rs` |
| 05 | 05-b / 05-c | designer | file 14, then file 15 (17 → 15) |
| 06 | 06-a | designer | file 13 → `vm_reclamation.rs` (15 → 14) |
| 07 | 07-a | designer | files 31 (incl. the CLI-S table test), 33, 34 (14 → 11) |
| 08 | 08-a | designer | move 17, 35 (3 VMs), 36, 22 (+ `wire_capture`/`guest_stack` modules); CP `shared_network_fail_stop_real_nft`; delete `kill_serve_owner` and `Lane::kill_serve` (their only callers have left) |
| 08 | 08-b | **crafter** | private `ServeLifetime::run_with`; `run` delegates; delete `ServeSignal::Kill` (+ `as_str` arm), `ServeExit::Killed` (+ `exit_code` arm), the `Kill` arm of `stop`, `ServeHandle::kill_for_test`, in one commit; precondition `grep -rn 'ServeSignal::Kill\|ServeExit::Killed\|kill_for_test\|kill_serve' crates/overdrive-cli` shows production uses only; no public item changes, no `cfg` on production code, no new trait in the API |
| 08 | 08-c | designer | move the doubles into `serve_lifetime.rs`, paste the three CLI-U bodies ("New tests"), delete file 30 and `serve_lifetime_support.rs` (its last importer leaves in this commit) (11 → 6) |
| 08 | 08-d | designer | `vsock-density` family and catalogue row, once Proposal P3 is ruled |
| 09 | 09-a | designer | A1 upgrade route in the helper; the three scripted tunnel tests of slice 09 (the refusal test landed in 03-b); `UpgradeClient`/`TunnelSession` |
| 09 | 09-b | designer | files 26, 27, 29; delete fixtures 18, 28, 9 with their last importer (6 → 0) |
| 10 | 10-a | **crafter + designer, one commit** | Two authors, one commit. Crafter: the production change in `xtask/src/placement_lint.rs` only (remove the `allowlist` parameter of `scan_cli_sources`, `CLI_SERVER_BOOT_ALLOWLIST`, the `stale-cli-server-boot-allowlist` rule with both emit sites, the `listed` binding and the module-doc bullet), guidance edits 1-7, the nextest CLI catch-all, CLI `Cargo.toml` dev-dependency and `kvm-tests = []` pruning (each decided by compile). Designer: replaces `mod tests` of `placement_lint.rs` with the end-shape module of "New tests" |
| 10 | 10-b | designer | A7, an independent commit (no dependency on 10-a): the 27 `workload_describe.rs` declaration edits (`guest = "cgroup-default"` to `host_pure`) and the move of `guest_end_observed_real_vmm{.rs,/facts.rs}` to `crates/overdrive-control-plane/tests/integration/` (with the `mod` line and any `[[test]]`/nextest filter that named it) |
| 10 | 10-c | designer | K1-K5 greps and the accounting check against `baseline-inventory.md` (the 174 and its "Outside the 174" section) |

**Compile ordering of 10-a.** `placement_lint.rs` is one compilation unit and its two halves are mutually dependent: the end-shape `mod tests` calls `scan_cli_sources(&sources)` (one argument), which does not compile until the crafter removes the parameter; the production code without the allowlist does not compile with the old `mod tests` (it still calls `scan_cli_sources(&sources, allowlist)`, names `LISTED` and has three allowlist-only tests). So neither half is committed alone and neither is verified alone: in the working tree the crafter edits the production items, the designer then replaces `mod tests` immediately after (before any `cargo check`, clippy or nextest run), and the pair is checked and committed together with `des-commit` over the owned paths of both. A `cargo check` between the two edits is expected to fail and is not a signal. The pre-commit check of the one commit is `cargo xtask metal run -- cargo nextest run -p xtask -E 'test(placement_lint)'`, which includes the guard in its end shape. The crafter does not write, move or edit a test body at any point; the designer does not edit production code.

DESIGN (as reconciled on 2026-12-28) places the `serve_lifetime_support.rs` deletion in the commit that moves file 30, which is 08-c: file 30 imports the support module until then, so it cannot leave with `run_with` (08-b). The Kill-path production deletion is one commit (08-b); the support file and file 30 leave together in 08-c. Both are inside slice 08 and the slice-08 review round sees both.

## Wave: DISTILL / [REF] RED classification

Detail: `distill/red-classification.md`. Summary: this feature moves tests whose behaviour already exists, so almost no test is RED by assertion on today's tree. DISTILL therefore commits no `#[should_panic]` pending scaffold (it would fail, because the body would pass). The kinds, each with its observable:

| Kind | Tests | Observable |
|---|---|---|
| GREEN_ON_ARRIVAL, authored and landed | the 5 CLI-U refusal tests in `serve.rs` (one default lane) | pass on native Metal; **each** of the five shown to fail with its stimulus withheld, and the refuse-before-probe ordering shown once by a one-off swap in production code (reverted, not retained) |
| SEAM_ABSENT, spec-only (unverified-compile) | 3 CLI-U lifetime tests; 3 scripted tunnel tests (slice 09); the 6 end-shape lint unit tests and the workspace guard | they do not compile today (no `run_with`, no upgrade route, `scan_cli_sources` takes an allowlist); the first DELIVER paste is GREEN, with the withheld-stimulus RED shown once (SC6) |
| DERIVED | moves and split parts | the source body is the oracle; each is RED-then-GREEN on native Metal at its destination before the source is deleted |

Gates run on Metal during DISTILL, all against the final working tree (`serve.rs` modules in the default lane): `cargo nextest run -p overdrive-cli --features integration-tests -E 'test(refusals_before_the_server_starts)'` 5 passed (`2079a07bc1784ae1832ceffb`), and the same without the feature 5 passed (`af1fd047a06e1c6d9c3695cf`); withheld stimulus, 5 of 5 FAIL on the intended assertion (`f1693394baa59b53c929268c`); one-off ordering swap in production code, the 4 node-file tests FAIL and the probe test passes (`9ea9d6cae6bb13fc099f9153`), reverted; `cargo clippy -p overdrive-cli --all-targets --features integration-tests -- -D warnings` clean (`c9a86dcc45612c2b0c96b27a`) and with `integration-tests,kvm-tests` clean (`3117d0118567f6475f160227`); `cargo xtask placement-lint` exit 0 (`911627157355930c04db8ec4`); `cargo fmt -p overdrive-cli --check` clean. `conformance-lint` and `dst-lint` were not run: no conformance or `core`-class source changed.

## Wave: DISTILL / [REF] Proposals and open items

Numbered, self-contained, none a blocker. Each needs the user's ruling before DELIVER touches it; none is built.

- **P1. A cheaper cover for A2 and the `ConnectionLost` mapping.** `pump_stdin_to_connection` and `pump_connection_to_stdout` (`commands/tunnel.rs:143`, `:177`) are generic over `AsyncRead`/`AsyncWrite`, and `relay_frames` returns `ConnectionLost` on EOF with no `END` (`:207`). Three in-crate `#[cfg(test)]` tests over `tokio::io::duplex` (end of stdin sends `HALF_CLOSE`; a silent stdin does not stall stdout; EOF with no `END` is `ConnectionLost`) compile against today's code with no helper, no A1 route and no V6 risk. Prevents the same failure A2 names; cost: three default-lane tests, no guest. DESIGN's A1 text says "no cheaper alternative keeps the mapping tested": this is one, but it does not exercise the real client plus 101 upgrade, which the approved A1/A2 route does. DISTILL authored the approved shape; the choice is yours. Recommendation: keep the approved route tests for the end-to-end shape and add nothing, unless V6 forces a raw TLS listener, in which case the in-crate tests are the cheaper cover.
- **P2 (resolved: approved as D30, now DESIGN's OQ-4 row; the covering test is strengthened to wait). A drop id for two assertions of `a_repaired_shared_network_loss_never_ends_serve`.** Its verdicts "the injected clock arms no fail-stop bound while the lifetime waits" and "a later operator SIGINT stops the serve lifetime with exit status 0" have no destination under DESIGN: the control-plane test cannot run `ServeLifetime`. The CLI-U `an_operator_interrupt_stops_a_healthy_serve_with_status_zero` asserts both observables on a healthy handle. Proposed D30: drop both, covered by that test. Alternative: a fifth CLI-U test (`a_fail_stop_request_that_never_arrives_arms_no_bound_and_a_later_interrupt_exits_zero`) holding them with a handle whose request is pending through an interval; cost: one more default-lane test. Recommendation: D30.
- **P3. The `vsock-density` family body is neither test-support nor pinned by DESIGN.** The bench crate cannot depend on `tests/conformance`, so `GuestWorld` is unavailable; the existing `vm-lifecycle` family boots through `overdrive_cli::commands::{deploy, serve::run_with_adapters}` and carries ~700 lines of private helpers (image, trace, serve boot). A new family needs those either copied or shared. Options: (a) extract the shared helpers into a `pub(crate)` module used by both families (edits an existing, working family); (b) copy what the new family needs (duplication, no change to the old family); (c) put the 64-VM measurement as a third profile on `vm-lifecycle` (DESIGN A5's rejected alternative). Recommendation: (a). The metric name `last_deploy_to_last_round_trip_ns` is pinned in "New tests".
- **P4. No `#[should_panic]` pending scaffolds.** The task asks that every pending test be RED by assertion; for a relocation of existing behaviour that is not achievable without writing a failing body for behaviour that works. The substitute is the one the DISCUSS ACs already state (AC1.3, SC6): RED with the stimulus withheld, shown once per moved test, GREEN retained. Recommendation: accept.
- **P5. Who deletes allowlist entries and nextest filters per slice.** See "DELIVER ownership split": the designer's move commit, so each commit is green. Crafter: slice 10 only.
- **P6. The `run_with` call-site and bound shape.** The three lifetime tests call `run_with(handle, requested, shutdown)` with method paths against `R: AsyncFnMut(&mut H) -> ServeShutdownRequest` and `D: AsyncFnOnce(H) -> Result<(), CliError>` (pinned in "Spec-only: serve lifetime"). The crafter's private signature is its own call (Gap 1), but the call-site shape above is what the pre-authored bodies assume; if the private shape differs, the designer edits one call line per test. Stated so the crafter is told the shape, not left to guess; it adds no public surface.
- **V6 remains the one unread validation item** (scripted upgrade over rustls). It does not change a pinned shape; if axum-server cannot answer the upgrade the helper uses a raw tokio-rustls listener. V10 (the 64-VM smoke replicate in the nextest budget) remains for DELIVER to measure.

No contradiction between DISCUSS and DESIGN, no unmapped baseline fn, no untracked deferral or scope limitation was found. No GitHub issue was created.

### Slice 07 review decisions

All approved by the user.

- F1 / B-1: the volume Service requests send the startup probes the production parser synthesises, not the explicit opt-out `[]`. `volume_survives.rs::default_startup_probes` parses a minimal `[service]` spec with one `[[listener]]` and no `[[health_check.startup]]` through `WorkloadSpecInput::from_toml_str` and serialises its `startup_probes` (the D15 `GuestListeners` descriptor, `workload_spec.rs::parse_startup_probes`), so the moved journeys run under the startup gate `overdrive deploy` applies.
- F2 / F4: the render halves dropped from the CLI sources are restored in `render_workload_describe.rs::workload_describe_renders_the_ratified_parts_of_each_boot_failure_cause`: the kernel-format render never contains "uefitoobig", "uefi", "firmware" or "too big" and reads as a "format" problem; the boot-deadline render contains `30000`; a multi-line console tail appears line by line for the never-beacons (`VmBootDeadlineExceeded`) and dies-before-beacon (`VmGuestExitUnreported`) causes (the `render.rs:537-541` multi-line branch). The table test and the new test carry `CONTRACT_SHAPE: pure-function` and an outcome anchor.
- F3: every VM deploy checks the server's acknowledgement. `PublicApi::deploy_vm_job` and `deploy_vm_job_sized` submit through `submit_workload`, which asserts status 200, `workload_id` equal to the submitted id, and outcome `inserted`. This replaces the dropped `assert_eq!(submit.workload_id, WORKLOAD_ID)`.
- F5 / S-1: the volume tests locate and check VMMs per allocation or per workload (`hypervisor_pid_for_alloc`, `no_cloud_hypervisor_process_for_alloc`, `no_cloud_hypervisor_process_for_workload` in `overdrive-testing/src/vmm_process.rs`), not by a host-global scan. `assert_no_allocation_scoped_vm_residue` and `no_cloud_hypervisor_process_for_alloc` had two copies (conformance and control plane); the one copy lives in `vmm_process.rs`.
- S-2: `staging_tempdir` lives in `tests/conformance/src/guest_world.rs` and the two conformance VM files that copied it use it.
- F6: `Journey::finish` (stop the workload, wait for every row terminal, tear down) and the `kill_server` assertion `residue.gateway.is_none()` are approved additions. The VMM is spawned with `kill_on_drop(false)` and the guest is the cleanup boundary, so a VMM still running when the body ends outlives the server and fails the teardown's restored-host check.
- B-H1: the graceful drain of a still-running VM at server shutdown is no longer exercised by the volume journeys: each ends by stopping its workload before the shutdown. Stated, not hidden; no test is added.
- F7 / D26: the golden-asserting test is `acceptance/render_workload_describe.rs::non_pending_allocations_render_byte_identically`, which compares the render to `ND295_SERVICE_GOLDEN` (`Memory:        1KiB` at `:1278`) and `ND295_JOB_GOLDEN` (`:1307`). The condition is met and the drop stands.
- S-3: the distinctness negatives are kept.
- S-5: the S-VM-40 RED scaffold is kept with `#[should_panic(expected = "RED scaffold")]` per AC4.4.
- S-4: the live references to the moved files are updated: the `conformance-lint: sim-arbiter-ok` pairing path in `quint_node_volume.rs` (now `tests/conformance/tests/volume_survives.rs::a_workload_stop_during_guest_boot_terminates_the_vmm_and_keeps_the_volume`) and its `:64` note, `examples/node-local-volume/README.md`, `overdrive-cli/Cargo.toml`, `vsock_support.rs`, `vmm_process.rs`, `vm_driver_stop_totality.rs` and `overdrive-core/tests/acceptance.rs`.

## Wave: DISTILL / [REF] User rulings on the DISTILL proposals (2026-12-28)

The user approved everything. Each proposal takes its recommendation:

- **P1:** keep the approved route-based A1/A2 tests. The in-crate `duplex` alternative applies only if V6 forces a raw TLS listener.
- **P2:** add drop **D30**. The CLI-U interrupt test covers both CLI-owned verdicts of `a_repaired_shared_network_loss_never_ends_serve`: no bound is armed while waiting, and a later SIGINT exits 0.
- **P3:** (a). Extract the shared `vm-lifecycle` helpers so the `vsock-density` family can use them. The metric is `first_deploy_to_last_round_trip_ns` (renamed at the slice 08 review when the window was corrected to the whole cohort; see OQ-5).
- **P4:** accepted. Moved tests are proven RED once by withholding the stimulus. They carry no `should_panic` scaffold.
- **P5:** accepted. Each slice deletes its allowlist entries and nextest filters in the move commit itself.
- **P6:** accepted. The designer adjusts the call line if the crafter's private `run_with` shape differs.

### Slice 02 review decisions (2026-12-29)

- S-4 / P-1: the three control-plane parts (`cluster_status_booted_registry`, `submit_udp_service_intent`, `submit_service_vm_driver_intent`) are not merged into one boot. Each maps to one source scenario and one contract shape (a booted status read; a committed UDP intent; a committed VM driver intent), so a failure names the scenario; one boot each is the cost of that.
- F1: the node-list CLI-S test scripts one row, as the server's boot writes it, and asserts the CLI maps it; D1 is reversed (see the OQ-4 table).
- F2: the converted deploy tests assert `outcome == Inserted` and the scripted digest as the CLI's mapping of the scripted acknowledgement (D7 to D11 narrowed or reversed, see the OQ-4 table).
- The `cluster_status_booted_registry` settle condition is `dispatched >= 1 && queued == 0`: a settle condition only, so `queued == 0` is not satisfied by a boot pass that has not started. `dispatched` is still not an assertion (D2).

### Slice 04 review decisions (2026-12-29)

All approved by the user.

- F1: the CLI operator-client test scripts the 400 on `POST /v1/routes` with `field: None` and asserts `None`, as production's `submit_route` does (only `withdraw_route` names `id`).
- F2: `route_answer` derives its status from the outcome: 201 for `Declared`, 200 for `Replaced` and `Unchanged`, as `submit_route` does. The CLI's mapping does not depend on the status among the successes, so no assertion turns on it; the script is faithful to production.
- F3 / B-1 / X-1: the redacted-500 wire body is asserted in the control-plane test for all three fault cases; D17 no longer drops anything (see the OQ-4 table).
- S-1: `gateway_status_wire.rs` uses `node::Node`; `get` and `post_json` were added to it (see "Test-support shapes").
- S-2: one `gateway_adapters` and one `write_public_key_files` in `tests/common/node_adapters.rs`, used by `gateway_status_wire.rs` and `public_ingress_gateway_boot_shutdown.rs`; both local copies are deleted. The conformance crate's `route_reference.rs` copy stays: it is another crate, and its home is the conformance harness.
- P-1 (sharing one guest between the two gateway-disabled conformance tests): not adopted, for the `run_server` node-global reasons recorded for slice 03 ("Shared guests not adopted").
- P-2 (the invalid-id 400 test in conformance): not adopted; the test stays in `tests/conformance/tests/public_ingress_gateway.rs` where DESIGN placed it.

### Slice 06 review decisions (2026-12-30)

All approved by the user.

- F1: every test in `vm_reclamation.rs` carries a `CONTRACT_SHAPE:` declaration. S-VM-25 (a) and (b) are `unbounded-preservation` (a terminal row stays byte-unchanged); the other nine are `bounded-change`. The S-VM-84 block regains its `@contract-shape:bounded-change` tag.
- F2: S-VM-25 (a) compares the stored row with `network_cleanup_pending` normalised out, as (b) does. That field is a describe-time lease projection and can flip between the seed read and the post-reboot read on the real dataplane.
- B-1: `guest_world::assert_vm_survived_server_loss(alloc_id)` asserts the scope and run directory exist and the VMM is alive. It runs after `kill_server` (S-VM-30, 23, 81, 28, 84c) and after the graceful shutdown in `restarted_vm_boots_from_a_clean_unmodified_rootfs_copy`, before the reboot. S-VM-84c also asserts the clone and its index link survive the kill.
- B-2: S-VM-84b asserts the clone and its index link exist while the VM is Running, as 84c does.
- F5: `poll_until_fresh_vm_running` is `poll_until_fresh_vm_running_after_reclaim`, since it requires a `PlatformReclaimed` predecessor.
- S-2: `WORKLOAD_SCOPES` and `VM_RUN_ROOT` are `pub` in `guest_world.rs`; the copies in `vm_reclamation.rs`, `vm_crash_mid_launch.rs` and `gateway.rs` are deleted.
- S-1: the `vm_boot_failure_vocabulary` nextest override comment no longer refers to "the two modules above".

Observation (another feature's test, not this slice's): `route_withdrawal` flaked in the slice 06 full run on its 2 s gateway shutdown deadline under load, and passed when run alone.

## Wave: DISTILL / [REF] Slice 08 review observations (step 08-04)

- **Uplink and non-mesh endpoint fixtures.** `UplinkGuard` and the guest-stack `RemoteNonMeshEndpoint` no longer shell out to `ip` and no longer carry a constant CIDR: both lease a `TestCidrLease` (`10.250.0.0/16` pool), build the veth pair through `overdrive_netlink::Client`, place the far end in an `overdrive_testing::netns::NetNs`, and release everything by `Drop`. The only direct `rtnetlink` call is the default route with metric 42662 (`Client` has no metric-carrying route, and an unmetered default would displace the host's own). The `subprocess-ok` markers are gone.
- **Harness helper deleted (D34).** `finish_after_authoritative_cleanup`, `panic_evidence` and the pure harness test were deleted together (OQ-4 D34; baseline row 150 is DROP). Chosen over routing the moved tests through the helper because their real cleanup is `GuestWorld::tear_down` / `Drop`, and wrapping it in the helper would only create a caller for the test's sake.
- **`wire_capture.rs`.** The live capture half was removed (see the test-support shapes row); the four decoder tests are unchanged.
- **`guest_lane`.** `arg` is deleted (`to_string()`), the free `wait_console` is private, and the fault matrix calls `GuestLane::wait_console`.
- **Pre-existing flake, not changed.** `a_guest_reset_ends_the_vmm_and_resets_every_far_end` observes `Eof` where it expects `Reset` when it runs beside other guests (run `e612f6f7b00879ba1023f3be`: 12 of 13; alone, run `5e1f1353dbdbe588c3fe6e09`: 5 of 5). It flaked in the CLI suite before this feature. The bug hunter (B-H1) suspects a production relay race rather than a test defect; the test is moved as it was, and the question is left to its own investigation.

## Wave: DISTILL / [REF] Slice 09 review decisions (step 09-02)

All approved by the user.

- D1 / B-1 / X-2: the established-connection check identifies the tunnel session's own connection. `UpgradeClient::open` records the local port from the 101 response's `hyper_util::client::legacy::connect::HttpInfo` (`TunnelSession::local_port`), and `connection_established` / `wait_connection_gone` look for that connection, from either end, in `/proc/net/tcp{,6}`. The baseline snapshot and `wait_established_equals` are deleted. `tests/conformance` gains the `hyper-util` workspace dependency (already in the lockfile) for the `HttpInfo` type. RED: session leaked, run `ae42b74a64227ef2e9289699`; GREEN: runs `a0a79e871d6fbb22595e721e`, `3c330cbf31efa949d4d051f9`, `28d1e95743c9581b18108901`.
- D2: `a_scripted_tunnel_refusal_prints_nothing_to_stdout` covers six refusal classes, each body built through `to_response` from production types: 404, 409 `tunnel_not_vm_service`, 409 `tunnel_port_not_declared`, 409 `tunnel_no_running_instance`, 409 `tunnel_alloc_not_running`, 502 `tunnel_guest_refused`. RED with one class answered 200 instead: run `47be849c700f9d227758800c` (`left: 200, right: 502`); GREEN: run `be317095e2c838cd09548628`.
- D3: the `operator_tunnel_routing` slow-timeout comment now matches the test bodies: the worst test is the failure-class journey at 720 s, so `terminate-after = 13` (720 / 60 = 12 is not strictly greater); the pin journey has three boot-id sessions, 710 s. The teardown comment adds the 10 s connection wait (800 s, still 14).
- D5: `TunnelReader::next_frame` panics when the stream ends with undecoded bytes (a partial frame), tracked by re-encoding each returned frame; a mid-frame abort is no longer `Dropped`.
- X-1: `UpgradeClient::from_trust_config` pins the operator CA exclusively (`tls_built_in_root_certs(false)`).
- S-1: `GuestLane::deploy_hold_service` delegates to `deploy_service(id, &[8080], args)`.
- Observation (production CLI, out of scope, user decides): `crates/overdrive-cli/src/http_client.rs:728-732` builds the operator client with `add_root_certificate(ca)` and keeps the built-in root store, so the CA is trusted in addition to the system roots rather than exclusively. This predates the feature.
- Observation (another feature's test): `public_ingress_gateway_route_service_identity::native_metal_kvm_public_ingress_gateway_still_serves_a_restarted_and_a_same_id_redeployed_service` failed once with a 502 under full-suite load in the slice 09 gate and passed when run alone.
