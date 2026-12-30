# cli-tests-own-cli-surface: DESIGN upstream changes

Changes DESIGN makes to the DISCUSS slice plan and acceptance criteria. The DISCUSS sections of `feature-delta.md` are not edited; this file and `feature-delta.md` § "Wave: DESIGN / [REF] Changed Assumptions" carry the revisions. The slice briefs under `slices/` are not rewritten by DESIGN; DISTILL reads this file first.

## Slice resizing

| Slice | DISCUSS | DESIGN | Reason |
|---|---|---|---|
| 01 | files 21, 23 (6 tests); allowlist 36 to 34 | files 21, 23, 32 (7 tests); 36 to 33 | R1's mitigation says slice 01 proves kill-and-reboot, but 21 and 23 never crash a server. File 32 (`vm_crash_mid_launch.rs`, one test) is the smallest consumer of both kill and reboot |
| 02 | files 1-6, 11, 12; 34 to 26 | unchanged; 33 to 25 | optional cut by file: 02a = helper + 1, 3, 4, 5, 11, 12; 02b = 2, 6 |
| 03 | files 10, 16, 19, 20, 24, 25 + `guest_activation_bound`; 26 to 20 | adds file 7 and `nested_virtualization_admission` (off-list, confirmed to boot the server through `node_configuration`); 7 allowlist files leave; 25 to 18 | file 7's four tests are control-plane refusals that need no guest and no tunnel client. Optional cut: 03a = 10, 16, 24, 25, gab, nva (25 to 21: only 10, 16, 24, 25 are allowlist entries; gab and nva are off-list); 03b = 7, 19, 20 (21 to 18) |
| 04 | file 8; 20 to 19 | unchanged; 18 to 17 | file has 9 tests, not 8 |
| 05 | files 14, 15; 19 to 17 | unchanged; 17 to 15 | file 14 has 15 tests, not 14. Must first promote or relocate the helpers file 15 exports (see slice order table) |
| 06 | files 13, 32; 17 to 15 | file 13 only; 15 to 14 | file 32 moved to slice 01 |
| 07 | files 31, 33, 34; 15 to 12 | unchanged; 14 to 11 | |
| 08 | files 17, 22, 30, 35, 36; 12 to 7 | unchanged; 11 to 6 | carries the Gap 1 resolution (file 30). Deletion order: `kill_serve_owner` and `Lane::kill_serve` with the moves of files 17, 35 and 36; the rest of the `Kill` path in the `run_with` commit; `serve_lifetime_support.rs` in the commit that moves file 30, its last importer. No part is blocked |
| 09 | files 7, 26, 27, 29 + 18, 28, 9; 7 to 0 | files 26, 27, 29 + 18, 28, 9; 6 to 0 | file 7 moved to slice 03 |
| 10 | close-out | unchanged, plus nextest catch-all removal and dev-dependency pruning, plus Addition A7: `workload_describe.rs` re-placed `host_pure` in the CLI (27 declaration edits) and `guest_end_observed_real_vmm.rs` + `facts.rs` moved to `overdrive-control-plane` (`kvm-tests` already declared; no Cargo change) | both files are off the allowlist and start no server; leaving them would break K3 |

Allowlist after each slice: 36, 33, 25, 18, 17, 15, 14, 11, 6, 0, 0.

## Acceptance-criteria changes

- AC1.1 "The 6 tests" becomes 7 (adds `vm_crash_mid_launch.rs`'s test); AC1.2 "Allowlist is 34" becomes 33.
- The DISCUSS allowlist ACs carry DESIGN's counts directly: AC1.2 33; AC2.1 33 to 25; AC3.1 25 to 18; AC4.1 17 to 11 over 6 files (#32 in slice 01); AC5.1 11 to 6; AC6.1 6 to 0 (#7 in slice 03).
- K3 reads 0 at close-out over the 33 test-bearing files of the 36, the two off-list server-booting files and the two A7 files; K5 baseline is 132, derived from the 174 baseline (K2); DoD 1, SC1 and AC3.3 also allow a drop under an approved tautology or non-production-state ruling (D4, D28, D29).
- AC3.1 "The 6 files (+ `guest_activation_bound.rs`)" becomes 7 files plus `guest_activation_bound.rs` and `nested_virtualization_admission.rs`; allowlist 25 to 18.
- AC3.2 "The 8 `node_configuration` tests keep their names and assertions in the owning suite": 4 boot-fact tests move to the control plane; the 4 refusal tests keep their names in a `#[cfg(test)]` module of `overdrive-cli/src/commands/serve.rs` (CLI-owned Display text and refusal ordering).
- AC3.4 is satisfied by the same split: the loader is control-plane owned and already tested there; the CLI-owned mapping stays a no-server test in the CLI.
- AC5.2 "The conformance harness exposes kill-and-reboot ... over the retained data directory": built in slice 01, not slice 08.
- AC6.1 loses file 7 (slice 03).
- AC7.1: the const, the stale rule and the three allowlist-only tests are deleted rather than emptied (OQ-8 (b)).

## User approval and changes since the first draft

The user approved the design on 2026-12-28 (`feature-delta.md` § "User approvals"): Gap 1 as resolved, A1 to A7 as narrowed, the per-test destinations, the drop list D1 to D30 and the revisions above. No decision is open.

- Gap 1 is resolved in slice 08 by a private `run_with` in `serve_lifetime.rs`. The `Kill` path is deleted in order: `kill_serve_owner` and `Lane::kill_serve` when their callers move; `ServeSignal::Kill`, `ServeExit::Killed` and `ServeHandle::kill_for_test` in the `run_with` commit (safe, `kill_serve_owner` is already gone); `serve_lifetime_support.rs` in the commit that moves file 30, which imports it until then.
- Addition A7 is in scope (slice 10): `workload_describe.rs` is re-placed `host_pure` in the CLI, and `guest_end_observed_real_vmm.rs` + `facts.rs` move to `overdrive-control-plane`, which already declares `kvm-tests`.
- The OQ-4 drop list is D1 to D30; D30 is the CLI verdicts of `a_repaired_shared_network_loss_never_ends_serve`, covered by the CLI-U interrupt test.
- The slice 07 render table names the eighth cause `VmConfinementUnavailable { control: UidDrop }`, read from `unservable_rootfs_directory_...`.
- Slice 01 no longer promotes `TeardownBound` (no destination consumes it) and records the before and after Metal wall time of `overdrive-system-conformance`.
- Slice 08: the real-nft fail-stop test goes to the control-plane suite (conformance gains no `overdrive-netlink`); the packet decoder and its 4 remaining tests stay in `tests/conformance/src`; `synthetic_d7_accounting_...` is dropped (D28); `early_observation_failure_...` stays as a pure harness test; the `vsock-density` family has one profile, one metric and 12 replicates.
- Slice 09 lands A1 (scripted upgrade route) and A2 (two CLI pump tests) before files 27 and 29 are deleted.
- Slice 02/03: the `cluster_and_node_commands` CP part keeps the `noop-heartbeat` registry assertion (only `dispatched >= 1` is dropped); `walking_skeleton`'s `replicas_running == 0` is dropped (D29).
- `.config/nextest.toml`: no package-wide `host-kernel-shared` entry for conformance; guest-placed binaries rely on the guest.
- Slice 08 review (step 08-04): `tests/conformance` gains `overdrive-netlink` and `rtnetlink` for the route-disjoint uplink and the non-mesh endpoint (typed link, address, route; no `ip` shell-outs). The "no `overdrive-netlink`" wording above concerned the real-nft test, which lives in the control plane. The `vsock-density` metric is `first_deploy_to_last_round_trip_ns` (within A5); `early_observation_failure_...` is dropped as D34.
