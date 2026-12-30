# Evolution: cli-tests-own-cli-surface (GH #428)

Finalized 2026-12-30. Waves run: DISCUSS, DESIGN, DISTILL, DELIVER (2026-12-28 to 2026-12-30). The feature changed where tests live. It changed no operator-visible behaviour and no public API.

## Observations that need your decision

These are findings the feature surfaced and did not resolve. None is a deferral and no GitHub issue was created for any of them.

1. **The vsock Reset-versus-Eof flake may be a production race.** `a_guest_reset_ends_the_vmm_and_resets_every_far_end` expects a connection `Reset` and sometimes observes `Eof` when it runs beside other guests. In run `e612f6f7b00879ba1023f3be` it passed 12 of 13 far ends. Alone, in run `5e1f1353dbdbe588c3fe6e09`, it passed 5 of 5. It flaked in the CLI suite before this feature, and we moved it unchanged. The slice 08 bug hunter suspects a race in the production relay, not a test defect. Nobody has investigated it. If it is a production race, a host flow can end in `Eof` where the design promises a reset.
2. **The production CLI trusts the built-in roots as well as the pinned CA.** `crates/overdrive-cli/src/http_client.rs:728-732` builds the operator client with `add_root_certificate(ca)` and keeps reqwest's built-in root store. The operator CA is trusted in addition to the system roots, not exclusively. This predates the feature. The conformance `UpgradeClient` pins the CA exclusively (`tls_built_in_root_certs(false)`), so the test client is stricter than the shipped CLI. Whether the CLI should pin exclusively is your call.
3. **Load flakes in tests that belong to other features.** Three tests failed once under full-suite load and passed alone:
   - `route_withdrawal` and `a_route_naming_a_declared_service_and_its_listener_is_accepted` hit the 2 s gateway shutdown drain deadline (slices 01 and 06 gates).
   - `public_ingress_gateway_route_service_identity::native_metal_kvm_public_ingress_gateway_still_serves_a_restarted_and_a_same_id_redeployed_service` returned a 502 (slice 09 gate).
   - `volume_survives` is also load-sensitive. Its journeys now stop the workload before the server shuts down, so they no longer exercise the graceful drain of a running VM (slice 07 review B-H1).

   The 2 s gateway deadline is the likeliest to bite CI.
4. **A control-plane `compile_fail` stderr from random-allocation-identity.** The fixture `crates/overdrive-control-plane/tests/compile_fail/lifecycle_event_does_not_carry_alloc_status_row.rs` needed its row's `ordinal` for the pinned `.stderr` (commit `57f45403c`, a random-allocation-identity commit). That fixture is another feature's. This feature added no compile-fail test. I include the item because the DELIVER orchestrator flagged it for you. I did not re-derive its cause beyond the commit message.
5. **The lint's token-scan limits.** `placement-lint` detects a server boot by scanning tokens. It does not see a `#[path]` include of a file outside `crates/overdrive-cli/tests`, and it does not see a boot hidden behind a differently named helper in another crate (slice 10 review B-H1). OQ-6 (a) ruled that the lint would not learn to follow cross-module reach, so this is the accepted limit. It means the empty allowlist guarantees the absence of the token shapes the lint knows, not of every possible boot.
6. **One test is not on the known-flake list.** `vm_reclamation::restart_orphan_terminal_row_is_byte_unchanged_after_reclamation` failed once in the final full conformance run. Its "before" snapshot predated the natural exit's terminal write. Slice 10 review fixed it to snapshot only the settled row. It passed alone before the fix (run `ae320a459603175a72b6c527`). I found no record of a full conformance run after the fix, so the O-wall figure below still carries the failure.
7. **Two comment-only matches remain for the criterion 3 grep.** `crates/overdrive-cli/tests/integration.rs:94` (rewritten at the slice 10 review) and the module doc of `acceptance/public_ingress_gateway.rs:8`, which names `serve::run_with_adapters` and is accurate. No code matches.

## Feature summary

GH #428 asked that system-behaviour tests stop living in `overdrive-cli`. Before this feature, 36 test files under `crates/overdrive-cli/tests/` started a real server in-process. The `placement-lint` rule `cli-test-starts-server` tolerated them through a 36-entry `CLI_SERVER_BOOT_ALLOWLIST` and a `stale-cli-server-boot-allowlist` rule that kept the list honest. Each of those tests drove a system contract through CLI command handlers, so a failure named the CLI as the owner when the server, worker, host or reconciler had broken.

The feature moved every test to the crate that owns the behaviour it proves:

- Contracts that span several owners, observed through the exported server handler and needing a real guest, went to `tests/conformance` (`overdrive-system-conformance`).
- Single-owner contracts went to `overdrive-control-plane` and `overdrive-host`.
- What the CLI itself owns (argument parsing, rendering, mapping a control-plane answer to a `CliError`) now runs against a scripted control plane, with no guest.
- The allowlist went from 36 entries to 0, and then the const, the stale rule and the three tests that existed only for them were deleted. The guard `the_workspace_cli_tests_hold_to_the_rule` stays and now reads "no file under `crates/overdrive-cli/tests` starts the server".

The feature changed no production behaviour. The only production edit is a private `run_with` in `crates/overdrive-cli/src/commands/serve_lifetime.rs` and the deletion of the test-only `Kill` path.

## Business context

An agent adding a test copies the precedent it finds. While 36 server-booting tests sat in the CLI crate, each new system test had a model to copy, and the guidance had to say "legacy, being moved, do not copy". Eight pending-migration references in rules and comments carried that message. The user's job was infrastructure only: every test sits with the behaviour it proves, so a failure names the owner that broke. The persona is Marcus as platform verification engineer, plus the implementing agents.

The five outcome KPIs were K1 allowlist entries, K2 tests lost, K3 CLI test files needing a guest, K4 pending-migration references, and K5 system tests driven through CLI handlers. The final values are in "Final figures".

## Key decisions

All decisions below were ruled or approved by the user. Nothing is open.

**DISCUSS rulings (2026-12-28).**

| ID | Ruling |
|---|---|
| OQ-1 | One feature, ten slices. Fixtures cross slices, so separate features would have duplicated DESIGN. |
| OQ-2 | A CLI-private scripted-control-plane helper, `tests/common/scripted_control_plane.rs`, instead of a seventh copy of the mint-CA, rustls, one-axum-route recipe. |
| OQ-3 | Cross-owner contracts go to conformance, single-owner contracts to the owning crate, shared helpers to `overdrive-testing`. DESIGN lists each helper for approval. |
| OQ-4 | An assertion is dropped only where a named existing test asserts the same observable, from a list approved at DESIGN. |
| OQ-5 | `vsock_density` keeps a 3-VM case in conformance. The 64-VM point becomes a benchmark family. |
| OQ-6 | `guest_activation_bound.rs` moves with slice 03. The dead helpers are deleted with their last importers. The lint does not learn cross-module reach. |
| OQ-7 | DESIGN checks whether a scripted handle can drive the CLI-owned `serve` logic. A need for new production surface returns to the user. |
| OQ-8 | The allowlist const, the stale rule and the allowlist-only tests are deleted. The workspace guard stays. |
| OQ-9 | D4 (infrastructure-only) waives the PO-review Dimension 0 for this feature. |

**Gap 1: `run_with`.** `ServeLifetime::run` was concrete over `ServeHandle`, which wraps the concrete `ServerHandle`. No scripted handle could drive its signal precedence, its 10 s `FAIL_STOP_OUTER_BOUND`, or its "no sleep armed" property. DESIGN added a private `run_with` that takes the handle's two operations as async closures. `run` is now a call to it. No public item changed, no `cfg` was added to production code, and no trait entered the crate API. The alternatives lost for stated reasons. Booting a real server inside a CLI test breaks `testing.md` ("never against a started server"). A module-private trait trips `private_bounds`. A public trait adds API for no gain. Moving the logic to the control plane is a production refactor. The `Kill` path (`ServeSignal::Kill`, `ServeExit::Killed`, `ServeHandle::kill_for_test`, `kill_serve_owner`, `Lane::kill_serve`, `serve_lifetime_support.rs`) was deleted in order as its callers left.

**Additions A1 to A7 (approved as narrowed).**

- A1: a scripted `101` upgrade route on the control-plane helper, so the CLI's `ConnectionLost` mapping (a drop after `101` with no `END`) keeps a test once the teardown file leaves. It answers the upgrade with `hyper::upgrade::on`, the call production makes, so no raw TLS listener was needed.
- A2: two CLI pump tests over that route (end of stdin sends `HALF_CLOSE`, and the stdin and stdout pumps are independent).
- A3: `libc` and `proptest` for conformance, and later `overdrive-netlink` and `rtnetlink` for typed uplink fixtures. Not `overdrive-cli`, which conformance must never import.
- A4: edits to `.config/nextest.toml`. No `host-kernel-shared` entry for guest-placed binaries, because the guest is the isolation boundary.
- A5: the `vsock-density` benchmark family: one profile `attachments-64`, one metric `first_deploy_to_last_round_trip_ns`, 12 replicates, 600 s per replicate, no gate, native substrate.
- A6: in-crate CLI tests for `serve` refusals (probe, node file) and the three serve-lifetime tests, in the default lane.
- A7: two off-list files with guest placements entered scope. `workload_describe.rs` (27 tests, none boots a server or touches the kernel) became `host_pure`. `guest_end_observed_real_vmm.rs` and its `facts.rs` moved to `overdrive-control-plane`.

**D1 to D34: duplicate-assertion drops.** Each drop names the existing test that asserts the same observable. Summary:

- Three whole tests are dropped. D4 is `http_client.rs::node_list_against_in_process_server_returns_ok` (duplicate of node-health boot tests). D28 is `synthetic_d7_accounting_rejects_competing_capture_counts`, which summed a hard-coded array and no change to production code could fail. D34 is `early_observation_failure_awaits_every_cleanup_owner_before_reporting`, whose helper had no caller outside its own test, so the helper and the test were deleted together.
- The other 31 drop assertion groups of tests whose remaining assertions moved. Most are server halves already covered in the control plane: `Inserted` acknowledgements (D5, D7 to D11), 404 and 400 bodies (D6, D13), restart outcomes (D14), gateway Route outcomes (D15 to D18), tunnel texts (D19, D20), render lines covered by golden tests (D21 to D26), and `replicas_running == 0` right after submit (D29), which only held because the test node composed no VM driver.
- Several drops were later narrowed or reversed at slice reviews. D1, D8, D9 and D11 were reversed and D7 and D10 narrowed at slice 02 (the CLI's own mapping of a scripted acknowledgement is asserted again). D17 was reversed at slice 04 (the redacted-500 wire body is asserted in the control plane).
- D30 to D33 cover CLI-owned `serve` verdicts. D31 to D33 were added at the slice 03 review for the probe-refusal test and D34 at slice 08, each approved for a stated reason.

**The vsock-density benchmark.** The 64-VM test was cohort-shaped, and `testing.md` says size a conformance contract by distinct paths and put cohorts in a benchmark. The conformance case runs at 3 VMs, the smallest count that distinguishes "unique" from "a pair" (the first test guards `ATTACHMENTS >= 3`). The 64-VM point became `families/vsock_density.rs`, built over helpers shared with `vm-lifecycle`. The loss of the 64-point correctness oracle is recorded and approved. The slice 08 review changed the metric window from the last deploy to the first deploy, so it covers the whole cohort. One smoke replicate ran in 40.2 s inside a `nested-cohort` guest (run `240b20b7cedfe91cb10d1487`). The benchmark itself was not run as an exclusive 12-replicate measurement.

**`kvm-tests` kept as a no-op.** The plan pruned `kvm-tests = []` from `overdrive-cli`. DISTILL reversed it. Live commands pass `-p overdrive-cli --features integration-tests,kvm-tests` in `infra/metal/README.md`, `website/content/docs/how-to/run-verification-on-metal.mdx`, `.claude/rules/testing.md` (twice) and another feature's roadmap. Removing the feature would fail each with "does not contain this feature". The feature stays as a deliberate no-op. The `integration-tests` forward and the unused dev-dependencies were pruned.

**Other rulings.** P1 to P6 on the DISTILL proposals were all approved as recommended. The route-based A1/A2 tests were kept, D30 was added, the benchmark helpers were extracted and shared, moved tests are proven RED once by withholding the stimulus (no `should_panic` scaffold), each slice deletes its own allowlist entries and nextest filters in the move commit, and the `run_with` call-site shape was passed to the crafter.

## Work completed

Twenty-one steps in ten slices, all with complete DES traces. The allowlist after each slice was 33, 25, 18, 17, 15, 14, 11, 6, 0, 0.

| Slice | Content | Commits |
|---|---|---|
| 01 | `GuestWorld`, `PublicApi::{alloc_status, restart_workload}`, kill and reboot. Moved `guest_public_dns`, `nested_virtualization_guest`, `vm_crash_mid_launch` to conformance. 36 to 33. | `da86c41c3`, `9322600b9`, `84f6efc28`, review `1b3c5c318` |
| 02 | Scripted control plane helper. Eight CLI files became `host_pure` tests, their server halves moved to the control plane. 33 to 25. | `678ebd152`, `9854e5919`, review `e1c79ac02` |
| 03 | Volume, nested virtualization, guest activation and node boot-fact tests to the control plane. Tunnel refusals to the control plane. `walking_skeleton` and `workload_restart` rewritten as CLI tests. `serve` refusals as in-crate tests. 25 to 18. | `22f0df917`, `77c553c37`, review `ba7e46cac` |
| 04 | `public_ingress_gateway` split across CLI scripted tests, conformance and control-plane status-wire tests. 18 to 17. | `f73ea856e`, review `b07e187c9` |
| 05 | VM fixture helpers promoted into `overdrive-testing`. `vm_stop_restart_and_vmm_death` and `vm_walking_skeleton` moved. 17 to 15. | `8813dd54e`, `203607a2a`, `acfd00d74`, review `71cfaeb85` |
| 06 | The eleven reclamation tests to `vm_reclamation.rs` in conformance. 15 to 14. | `78d019f66`, review `54c669660` |
| 07 | `vm_boot_failure_vocabulary`, `vm_resources_sizing`, `volume_survives` moved, with a CLI render-table test. 14 to 11. | `2e2133e8f`, review `47f6dc2fe` |
| 08 | Vsock fault matrix, density at 3 VMs, vsock walking skeleton and guest-stack tests to conformance. `run_with` landed, the `Kill` path deleted, three serve-lifetime CLI tests added, `vsock-density` family added. 11 to 6. | `84927b377`, `f24799fbb`, `6ed4ef579`, `4ff397baa`, `7abfc7a32`, review `7c4c7f1bd` |
| 09 | Scripted upgrade route, three scripted tunnel tests, conformance `UpgradeClient`. Operator tunnel suites moved, CLI fixtures retired. 6 to 0. | `9ad8b9d32`, `b7bd5b204`, review `d243d677e` |
| 10 | `workload_describe` re-placed `host_pure` and the real-VMM end read moved. Allowlist, stale rule and their tests deleted, guidance edited, nextest catch-all removed, dev-dependencies pruned. K1 to K5 accounting. | `7666b248e`, `274091cd9`, `0d2e4be24`, review `b6dfe8b46` |

Waves before DELIVER: DISCUSS `620df2f16` and `592d56cbc`, DESIGN `64dba8950`, `8b5a0a4a4` and `34383d629`, DISTILL `e64fcad1c`, `d8b90f8f7`, `9ea594910` and `3af88a8c1`, roadmap `acad839ca`. The `chore(...): DES progress` and `DES log` commits record each step's trace.

## Final figures

| KPI | Baseline | Final | Evidence |
|---|---|---|---|
| K1 allowlist entries and `cli-test-starts-server` findings | 36 | 0 and 0 | grep for `CLI_SERVER_BOOT_ALLOWLIST` and `stale-cli-server-boot-allowlist` finds nothing. `placement-lint` exit 0 (run `8e4627dd6ecebfa4553890fc`). |
| K2 tests lost | 0 of 174 | 0 of 174, and 0 of the 28 A7 rows | 171 baseline rows resolve to a destination, 3 are approved whole-test drops (rows 23, 145, 150: D4, D28, D34). Compared against `nextest list` of four packages: conformance 138, CLI 257, control plane 1912, host 123 tests. |
| K3 CLI test files with a guest or kvm placement | 33 + 2 + 2 files | 0 | The only `overdrive_test(` arguments left in the CLI crate are 27 `host_pure`. |
| K4 pending-migration references | 8 | 0 | grep for `#428` in CLI, `placement_lint.rs`, rules and `CLAUDE.md` finds nothing. |
| K5 system tests driven through CLI handlers | 132 | 0 | No `overdrive_cli` import in `tests/conformance` or the control-plane, host and worker tests. `cargo tree -p overdrive-system-conformance` has no `overdrive-cli`. |

The accounting oracle is `distill/baseline-inventory.md` with 174 rows. Each row's destination was checked against `nextest list` of its destination package, and 206 destination file stems all exist.

**Conformance O-wall (nextest run time of `overdrive-system-conformance` on native Metal).** Before slice 01 it was 544.072 s for 43 tests. After slice 05 it was 558.5 s for 71 tests. After slice 09 it was 570.43 s for 138 tests. At close-out it was 604.713 s for 138 tests, with 137 passing and one failure (see observation 6). That is +11% for 3.2 times the tests. The 34 s over slice 09 is attributed to the failed test's 58.8 s guest attempt and host load. The final figure is one measurement of a loaded host and is not a controlled benchmark.

**CLI suite.** The CLI crate went from 373 to 240 test attributes, and from 79 to 50 files under `tests/`. The diff against the pre-feature baseline for `crates/overdrive-cli` is 2,542 insertions and 25,789 deletions. The shrinkage includes new tests the CLI gained (scripted CLI-S tests, 8 in-crate CLI-U tests, the two A2 pump tests). These counts are `#[test]` and `#[tokio::test]` attribute lines from `git grep`, not a `nextest list`. The nextest listing with features reads 257 for the CLI today.

## Lessons learned and issues encountered

**Reviewers repeatedly caught scripted answers production cannot produce.** A scripted control plane is only as honest as its script. The slice 02 review found a node-list test scripting a row the server never writes. The slice 04 review found a scripted 400 carrying a `field` that production's `submit_route` leaves empty, and a status code that did not follow the outcome. Slice 09 found six refusal bodies that had to be built through the production `to_response`, not hand-written. The rule that held up: build every scripted body by serialising the response type the client decodes, and check each status and field against the real handler.

**Default startup probes were lost in translation.** The slice 07 review found the moved volume tests deploying with the explicit opt-out `[]`, so they ran without the startup gate `overdrive deploy` applies. `volume_survives.rs::default_startup_probes` now parses a minimal service spec through `WorkloadSpecInput::from_toml_str` and uses the probes production synthesises.

**Workload-name-keyed allocation-id assumptions.** Tests located VMMs by searching for the workload name inside the allocation id. Allocation ids are no longer shaped that way. Commit `84927b377` stopped doing that, and slice 07 moved the volume tests to `hypervisor_pid_for_alloc` and per-allocation checks in `overdrive-testing/src/vmm_process.rs`, not a host-global scan.

**Helper duplication.** Each slice's review found the same helpers copied into the files that moved. Examples: `assert_no_allocation_scoped_vm_residue` (two copies), `staging_tempdir` (three), `WORKLOAD_SCOPES` and `VM_RUN_ROOT` (three), `gateway_adapters` and `write_public_key_files` (two), and `deploy_hold_service`. Each now has one home, in `overdrive-testing`, `guest_world.rs` or `tests/common/`.

**Restored assertions and honest cleanup.** Slice 07 restored render halves dropped from the CLI sources, such as the kernel-format render never containing "firmware". Slice 06 added `assert_vm_survived_server_loss` after every kill. The slice 09 review made the tunnel session identify its own TCP connection by local port, in place of a baseline snapshot of established connections that other traffic could disturb.

**Shell-outs in new fixtures.** The slice 08 review replaced `ip` shell-outs and constant CIDRs in the uplink and non-mesh endpoint fixtures with `TestCidrLease`, `overdrive_netlink::Client` and `NetNs`. The default route with metric 42662 is the one direct `rtnetlink` call, because `Client` has no metric-carrying route.

**Process notes.**

- `cargo xtask metal run -- cargo nextest list` is refused by the ordinary-run grammar, so the accounting listings ran with `--exclusive`. Each held the maintenance barrier for a compile and ran no test.
- The DESIGN step was approved once ("approve everything, do everything", 2026-12-28), and every later addition went to the user at its slice review. No decision stayed open, and no GitHub issue was created.
- DESIGN wrote no ADR. The decisions are recorded in the feature delta.

## Links

Permanent artifacts this feature changed or created:

- `xtask/src/placement_lint.rs`: the end-shape lint with the rule `cli-test-starts-server` and no allowlist.
- `tests/conformance/` (`overdrive-system-conformance`): `GuestWorld`, `PublicApi`, `UpgradeClient`, and the moved guest-placed suites.
- `crates/overdrive-testing/src/vmm_process.rs` and the extended `vm_fixture`.
- `crates/overdrive-cli/tests/common/scripted_control_plane.rs` and `crates/overdrive-cli/src/commands/serve.rs` and `serve_lifetime.rs` (in-crate tests and `run_with`).
- `crates/overdrive-bench-families/src/families/vsock_density.rs` and its row in `benchmarks/catalogue.md`.
- `crates/overdrive-cli/CLAUDE.md` § "Test scope", `.claude/rules/testing.md`, `.config/nextest.toml` (guidance and filters edited).

Delivery history (kept in place, not copied):

- `docs/feature/cli-tests-own-cli-surface/feature-delta.md`: DISCUSS, DESIGN, DISTILL, with every slice's review decisions.
- `docs/feature/cli-tests-own-cli-surface/design/upstream-changes.md`
- `docs/feature/cli-tests-own-cli-surface/distill/baseline-inventory.md` and `red-classification.md`
- `docs/feature/cli-tests-own-cli-surface/deliver/roadmap.json`, `execution-log.json`, `validation-budget.md`, `close-out-accounting.md`
- `docs/feature/cli-tests-own-cli-surface/slices/slice-01` to `slice-10`

## Finalization record

- **EDD expectations.** None. The feature changes no operator-visible behaviour, and moves only tests, test-support, lint and guidance.
- **Website docs.** No page changed; the reason is recorded in `docs/feature/cli-tests-own-cli-surface/finalize/docs-review.md`.
- **Blog post.** `website/content/blog/tests-live-with-what-they-prove.mdx`. Gates `bun run typecheck`, `lint`, `build` and `test:blog` all exit 0.
- **Review.** An independent `nw-documentarist-reviewer` ran two rounds and approved after the residual fix. The record is at `docs/feature/cli-tests-own-cli-surface/finalize/docs-review.md`.
- **Issues closed.** GH #428 ("Move system-behaviour tests out of overdrive-cli"). It was verified with `gh issue view 428 --comments` (no comments; done-when: no CLI test starts the server and `CLI_SERVER_BOOT_ALLOWLIST` is empty). Both conditions hold: the allowlist and its rule are deleted, and `placement-lint` reports `cli-test-starts-server` for any new case.
- **Metal cleanup.** Done 2026-12-30. No evidence needed pulling, because every record is committed locally. The workspace's remote checkout `overdrive-worktrees/25c92384…`, bound to this worktree, was removed after confirming no process had its working directory there and no checkout lock was held. Box `/home` usage went from 1.1 TB to 904 GB.
- **Session files.** `.nwave/des/deliver-session.json` removed. `deliver/.develop-progress.json` was already absent. `.nwave/des/commit.lock` and `.nwave/des/logs` are shared DES state and stay. The feature directory `docs/feature/cli-tests-own-cli-surface/` is kept as delivery history.
