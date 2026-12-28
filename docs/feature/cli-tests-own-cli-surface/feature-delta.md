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

Sizes: slices 02, 05 and 09 are at or over the 3-day limit and DESIGN may cut them; the cut line is by file, never by half a file. Order is learning leverage first, bounded by the importer graph (slice 09 comes last because it needs the promoted helpers and the `Lane` equivalent from 01 and 05).

## Wave: DISCUSS / [REF] System constraints (apply to every story)

- SC1 Each moved test keeps its name and its exact assertions, or, when split, each assertion appears in exactly one destination test; test selection (`-E 'test(...)'` filters and `#[overdrive_test]` placement) is preserved.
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
- [ ] AC1.1 The 6 tests exist in `tests/conformance` with their original names and assertions; the two source files are deleted.
- [ ] AC1.2 Allowlist is 34 entries; `placement-lint` and `conformance-lint` are clean.
- [ ] AC1.3 Each test carries `#[overdrive_test(guest = "cgroup-default", profile = "nested")]` (or the profile DESIGN pins) and runs green on an ordinary native Metal run.
- [ ] AC1.4 `tests/conformance/Cargo.toml` has no `overdrive-cli` dependency.

**Outcome KPI.** Who: agents adding a real-guest test. Does what: find one conformance precedent instead of a CLI precedent. By how much: allowlist 36 → 34 after this slice; conformance real-guest `Lane`-shaped precedents 0 → 2 files. Measured by: `placement-lint` listing and the conformance test list. Baseline: 0 conformance precedents of this shape (K1, K3 carry the feature-level targets).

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
- [ ] AC2.1 The 8 files (#1-6, 11, 12) no longer start the server and are off the allowlist (34 → 26).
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
- [ ] AC3.1 The 6 files (+ `guest_activation_bound.rs` per OQ-6) no longer start the server; allowlist 26 → 20.
- [ ] AC3.2 The 8 `node_configuration` tests keep their names and assertions in the owning suite.
- [ ] AC3.3 Each split test's CLI assertions and system assertions are listed in a mapping table in the feature artifacts; no assertion appears in neither or both.
- [ ] AC3.4 If the node-file loader is CLI-owned, the loader tests stay in the CLI as host_pure tests (no server) and the boot-refusal-by-node-file claim is recorded as such.

**Outcome KPI.** Who: owners of control-plane boot. Does what: see boot-refusal regressions fail in their own crate. By how much: boot-refusal tests in the CLI crate 12 → 0. Measured by: placement-lint listing and nextest list per crate. Baseline: 12 (8 + 4).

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
- [ ] AC4.1 Files #13, 14, 15, 31, 32, 33, 34 no longer start the server; allowlist falls by 7 across slices 05-07 (19 → 12).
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
- [ ] AC5.1 Files #17, 22, 30, 35, 36 no longer start the server; allowlist 12 → 7.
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
- [ ] AC6.1 Files #7, 26, 27, 29 and fixtures #28, #18, #9 are gone from the CLI crate; allowlist 7 → 0.
- [ ] AC6.2 `acceptance/tunnel_cli_surface.rs` is unchanged and still passes.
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
- [ ] AC7.4 `grep -rn "428" crates/overdrive-cli xtask/src/placement_lint.rs .claude/rules` returns no match describing a pending migration.

**Outcome KPI.** Who: agents reading the guidance. Does what: find no instruction to copy a server-booting CLI test. By how much: references to a pending migration 8 → 0. Measured by: grep. Baseline: 8 (`CLAUDE.md:41`, `testing.md:53`, `testing.md:2133`, `placement_lint.rs:164,171,192,316,324`).

## Wave: DISCUSS / [REF] Definition of Done (9 items, applies to the feature and to each slice)

1. **Accounting.** The baseline test list (nextest list of every test fn in the 36 files) is committed with its destination; after each slice every baseline test is "moved under its name", "split with each assertion mapped once", or "dropped with a named covering test approved by the user" (OQ-4). Tests lost without an approved mapping: 0.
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
| K2 | Marcus reviewing the migration | loses no test | tests lost 0 of ≈165 baseline fns; every assertion mapped once | no baseline recorded by the precedent | accounting table vs `nextest list` | Guardrail |
| K3 | CLI crate test runs | need no guest | CLI test files with a guest or kvm placement 33 (36 less the 3 fixtures; DISTILL confirms) → 0 | ≈33 | placement declarations | Leading |
| K4 | Agents reading guidance | find no pending-migration language | references 8 → 0 | 8 | grep | Leading |
| K5 | Owners of server behaviour | see regressions fail in their own crate | system test fns driven through CLI handlers ≈140 → 0 | ≈140 | grep `overdrive_cli::commands` under system tests | Leading |

Guardrails: the default host lane stays under its 60 s per-test budget; every existing placement kind keeps its meaning; no new `#[ignore]` without a named missing resource.

Measurement plan: K1 and K3 per slice from `placement-lint` and the placement records; K2 from the accounting table at each slice's review; K4 and K5 by grep at the close-out.

## Wave: DISCUSS / [REF] Definition of Ready (hard gate)

Evaluated per story. All 9 items pass for US-CTO-1 to US-CTO-7 except items marked open.

| Item | Result | Evidence |
|---|---|---|
| 1 Problem in domain language | PASS | each story names the file and the failure it causes |
| 2 Persona | PASS | Marcus plus implementing agents |
| 3 3+ domain examples with real data | PASS | real file and test names (infrastructure work: the data is the tests) |
| 4 UAT 3-7 scenarios | PASS | 4-6 each |
| 5 AC from UAT | PASS | |
| 6 Right-sized | OPEN for US-CTO-2, 4, 6 | each spans more than 3 days; slice cut lines named; DESIGN confirms (OQ-1) |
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

- Any operator-visible behaviour change; any new production API.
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
