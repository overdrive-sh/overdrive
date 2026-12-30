# Close-out accounting (step 10-03)

Oracle: `distill/baseline-inventory.md` (174 baseline rows, plus the 28 A7 rows in "Outside the 174"). Tree: HEAD `9d708e12bf887c9fd85b3df5f6a6c40e63008036`, only `.serena/project.yml` and `deliver/execution-log.json` dirty. Host: `administrator@173.208.208.92`, native x86_64/KVM, guest kernel 7.0.0-48-generic.

## Result

| Check | Result |
|---|---|
| Baseline rows resolved (174) | 174 of 174: 171 resolve to a destination named by their row; 3 are approved whole-test drops (row 23 D4, row 145 D28, row 150 D34) |
| A7 rows resolved (28) | 28 of 28 (27 `workload_describe` re-placed `host_pure`, 1 moved to `overdrive-control-plane`) |
| Unmapped | 0 |
| Tests lost | 0 |
| Gaps to surface | 1 destination rename (row 155) and 1 test not on the known-flake list (see "Surfaced to the user") |

## How the comparison was made

The inventory table was parsed (202 rows: 174 + 28). For each row, every destination part was checked against the `cargo nextest list` output of its destination package:

- a part that names a function (`file.rs::fn`, including the SPLIT "new part" functions) must list that function in the part's package;
- a part that names only a file (`cp/x.rs`, `conf/x.rs`, `host/x.rs`, `cli/tests/.../x.rs`) must list the source function name, and the file's module must exist in the package listing (206 file-stem checks, 0 missing);
- `conf-lib` and `cli/src` parts (LIB, CLI-U) are matched by function name in the package listing;
- a DROP row is accepted only on its drop id.

Listings (`cargo xtask metal run --exclusive -- cargo nextest list -p <pkg> ...`, features as the step names them):

| Package | Features | Tests listed | Metal run |
|---|---|---|---|
| `overdrive-system-conformance` | `integration-tests` | 138 | `35c933734bd78345c2bf9812` |
| `overdrive-cli` | `integration-tests,kvm-tests` | 257 | `2f0f2505d96a2eeea9ecd533` |
| `overdrive-control-plane` | `integration-tests,kvm-tests` | 1912 | `75de71bae35959adc17cab9d` |
| `overdrive-host` | `integration-tests,kvm-tests` | 123 | `fc5fede409ba1e47184613a8` |

`overdrive-testing`, `overdrive-bench-families` and `xtask` were not listed: no baseline or A7 row names a destination in them.

Deviation from the step text: `cargo xtask metal run -- cargo nextest list ...` refuses with `unsupported_ordinary_command` (status 64), because the ordinary-run grammar accepts `nextest run`, not `nextest list`. The listings therefore ran with `--exclusive`. They run no test; each took the exclusive maintenance barrier for the length of a compile and a listing.

### Drop ids

D1 to D30 appear in the "drop id" column of the rows. D31 to D33 are carried by row 35 (`serve_probe_refusal`, CLI-U) in its destination text, and D34 is row 150. All 34 ids of the feature-delta OQ-4 list are accounted for. Whole-test drops: D4 (row 23), D28 (row 145), D34 (row 150); the other ids drop assertions of a test whose other assertions keep a destination.

### A7 oracle

- `integration::workload_describe::` lists 27 tests in `overdrive-cli`; `grep -c 'guest = ' crates/overdrive-cli/tests/integration/workload_describe.rs` is 0; 27 `#[overdrive_test(host_pure)]` declarations remain in the CLI crate and no other `overdrive_test(` argument exists there.
- `integration::guest_end_observed_real_vmm::facts::the_end_of_a_real_vmm_carries_the_kill_that_ended_it_while_the_exit_gate_is_still_closed` is listed in `overdrive-control-plane` (with `kvm-tests`); `grep -rn guest_end_observed crates/overdrive-cli` returns nothing.

## K1 to K5 (DISCUSS KPI table)

| KPI | Baseline | Actual | Evidence |
|---|---|---|---|
| K1 allowlist entries / `cli-test-starts-server` findings | 36 | 0 / 0 | `grep -rn 'CLI_SERVER_BOOT_ALLOWLIST\|stale-cli-server-boot-allowlist' xtask crates .claude` returns nothing; `cargo xtask metal run -- cargo xtask placement-lint` exit 0, no finding (run `8e4627dd6ecebfa4553890fc`) |
| K2 tests lost | 0 of 174 | 0 of 174 (and 0 of the 28 A7) | the table above |
| K3 CLI test files with a guest or kvm placement | 33 + 2 + 2 files | 0 | `grep -rln 'guest = "cgroup-default"' crates/overdrive-cli/tests` returns nothing; `grep -rln 'kvm-tests\|guest =' crates/overdrive-cli/tests crates/overdrive-cli/src` returns nothing; the only `overdrive_test(` arguments in the CLI crate are the 27 `host_pure`; placement-lint exit 0 |
| K4 pending-migration references | 8 | 0 | `grep -rnE '#428\|issues/428' crates/overdrive-cli xtask/src/placement_lint.rs .claude/rules CLAUDE.md` returns nothing (AC7.4) |
| K5 system test fns driven through CLI handlers | 132 | 0 | no `overdrive_cli` import or call in `tests/conformance`, `crates/overdrive-control-plane/tests`, `crates/overdrive-host/tests`, `crates/overdrive-worker/tests`; two doc-comment mentions only (below); `cargo tree -p overdrive-system-conformance` has no `overdrive-cli` |

## Criterion 3 grep (`run_server|run_with_adapters|serve::run|serve_fixture` under `crates/overdrive-cli/tests`)

The grep is not empty: two comment lines match, and no code does.

- `crates/overdrive-cli/tests/integration.rs:94`: a historical comment on the `workload_restart` entry ("driven as a direct CLI handler-call against an in-process run_server").
- `crates/overdrive-cli/tests/acceptance/public_ingress_gateway.rs:8`: a module doc naming `serve::run_with_adapters` as the place `ServeArgs::gateway_config` runs first; the test itself calls `ServeArgs::gateway_config`.

Neither starts a server and placement-lint reports none. They are surfaced rather than edited, as this step is accounting only.

`cargo tree -p overdrive-system-conformance | grep overdrive-cli` returns nothing.

## Surfaced to the user (not patched in this step)

1. **Row 155 destination renamed (resolved).** The destination test is `a_repaired_shared_network_loss_never_requests_shutdown` (`crates/overdrive-control-plane/tests/integration/shared_network_fail_stop_real_nft.rs:480`), the server half; the inventory row 155 now records the rename from `a_repaired_shared_network_loss_never_ends_serve`.
2. **Two comment-only matches** for the criterion 3 grep (above). The `integration.rs` comment is rewritten in slice 10 review; the `public_ingress_gateway.rs` doc is accurate and stays.
3. **One test failed in the full conformance run and is not on the known-flake list**: `vm_reclamation::restart_orphan_terminal_row_is_byte_unchanged_after_reclamation`. Under a loaded run its first-observed row (`exit_code: None`, `terminal: None`, `c=4`) differed from the row after reclamation (`exit_code: Some(0)`, `terminal: Completed`, `c=8`): the "before" snapshot was taken before the natural exit's terminal write. Rerun alone it passed (18.16 s, run `ae320a459603175a72b6c527`). It was a snapshot race in the moved test, not a lost or changed assertion (moved in slice 06, `78d019f66`). Resolved in slice 10 review: the test now snapshots only the settled row (`state == Terminated && terminal.is_some()`), and the failed-stop twin waits for the shim's `Stopped { by: Reconciler }` row.
