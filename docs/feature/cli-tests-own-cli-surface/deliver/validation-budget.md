# Validation budget

## O-wall: Metal wall time of the conformance package

Measured before any test moves into `overdrive-system-conformance`, as the
reference for the later slices' wall-time growth.

| Field | Value |
|---|---|
| Command | `cargo xtask metal run -- cargo nextest run -p overdrive-system-conformance --features integration-tests` |
| Commit | `acad839cacdf39fa2e2ffd65182da4cee3320add` (tree clean for `tests/conformance`) |
| Host | `administrator@173.208.208.92`, native x86_64/KVM (`substrate=native`), guest kernel 7.0.0-48-generic |
| Tests | 43 run, 43 passed (2 slow), 0 skipped, 9 binaries |
| nextest run time (O-wall) | 544.072 s |
| Whole command, incl. sync and incremental compile | 606 s |
| Prerequisites run first | `bpf-build`, `guest-kit-prepare` (the guest kit lane was not prepared on the remote tree) |

For comparison, the same suite after slice 01-01's test-support changes
(identical host): nextest 546.145 s, 43 passed. One earlier full run of the
changed tree failed a single test, a gateway shutdown 2 s drain timeout in
`a_route_naming_a_declared_service_and_its_listener_is_accepted`; the test
passed alone and in the next full run.

## O-wall after step 01-02 (guest_public_dns, nested_virtualization_guest, vm_crash_mid_launch moved)

| Field | O-wall before | O-wall after 01-02 |
|---|---|---|
| Command | `cargo xtask metal run -- cargo nextest run -p overdrive-system-conformance --features integration-tests` | same |
| Host | native x86_64/KVM, guest kernel 7.0.0-48-generic | same |
| Tests | 43 run, 43 passed | 50 run, 50 passed (3 slow) |
| nextest run time | 544.072 s | 555.530 s (Metal run `66f8ba62debe82a5e50ed8ca`) |

Growth is +11.5 s over the before figure (+9.4 s over the post-01-01 figure of 546.145 s) for seven added tests, each in its own guest. The seven moved tests alone run in 19.0 s wall (run `98b2bd9203d5bf138164144c`), so the growth is the boot-count arithmetic (seven extra guest boots, mostly overlapped by the parallel scheduler) and nothing beyond it. Nothing to flag for the user.

## O-wall after slice 05 (VM run, stop, restart and crash tests moved)

| Field | O-wall before slice 01 | O-wall after slice 05 |
|---|---|---|
| Command | `cargo xtask metal run -- cargo nextest run -p overdrive-system-conformance --features integration-tests` | same |
| Host | native x86_64/KVM, guest kernel 7.0.0-48-generic | same |
| Tests | 43 run, 43 passed | 71 run |
| nextest run time | 544.072 s | 558.5 s |

Growth is +14.4 s for 28 added tests. Guest-placed tests run in parallel guests, each its own fresh guest, so the wall time grows with the boot-count arithmetic and the longest single test, not with the sum of the added tests. Nothing to flag for the user.

### `VmFixture::provision` lock scope

`provision` takes an `flock` on `<staging_root>/.provision-lock`. In a guest-placed test the staging root is `/srv/vm/metal/<run-id>` (or `/srv/vm/overdrive-testing`) on the XFS image the guest mounts at `/srv/vm` itself (`prepare_nested_attempt`, `crates/overdrive-testing/src/guest_suite.rs`), so the lock file is on the guest's own filesystem. The lock is therefore per guest: it serialises only provisioning calls inside one guest, and guests running in parallel on the host never contend on it.


## V10: the `vsock-density` smoke replicate (step 08-04, revised at the slice 08 review)

| Field | Value |
|---|---|
| Command | `cargo xtask metal run -- cargo nextest run -p overdrive-bench-families --features integration-tests -E 'test(vsock_density)'` |
| Host | native x86_64/KVM, guest kernel 7.0.0-48-generic |
| Test | `families::vsock_density::smoke_vsock_density_attachments`, 1 run, 1 passed (Metal run `240b20b7cedfe91cb10d1487`) |
| Guest profile | `nested-cohort` (sized for the 64 x 128 MiB cohort; exec bound 1,200 s). The first review-fix run used the standard `nested` profile resources and is superseded |
| Smoke replicate wall time | 40.2 s (nextest summary), inside a `nested-cohort` `cgroup-default` guest, 64 VMs, warm image and kernel |
| Bound | the family's 600 s per-replicate bound, now counted from the first deploy over the deploy loop, the peer's last observation and the terminal rows together |
| Exclusive-run duration | 12 replicates at about 40 s each plus boot, a few minutes; the catalogue row states the bound as the ceiling |

The smoke fits the nextest budget. Nothing to surface to the user. The same lane's `vm_lifecycle`
tests, unchanged (10 passed, run `ae0358d090e98e1c6e31c99d`, which also ran the smoke).

## V6: the scripted helper answers an HTTP/1 upgrade over rustls (step 09-01)

Resolved: holds. `scripted_control_plane.rs` answers `101` with `Connection: Upgrade` and `Upgrade: overdrive-tunnel/1` from its existing axum-server handler and takes the upgraded connection with `hyper::upgrade::on(&mut request)`, the call the production tunnel handler makes, wrapped in `hyper_util::rt::TokioIo`. No raw tokio-rustls listener was needed, so the helper still takes its TLS config from `load_server_tls_config(&mint_ephemeral_ca())`, spells no `ServerConfig`, and user ruling P1 (the in-crate `duplex` alternative) does not apply. Evidence: the three scripted tunnel tests ran against it on native Metal (RED `e6290b901ed7272947a101de`, GREEN `7d9ada87052744807fe222d8`), `placement-lint` run `fd08445baf8d1a3f1e7240ce` exit 0. The helper's pinned capability is unchanged. It adds `hyper` and `hyper-util` (workspace entries) to the `overdrive-cli` dev-dependencies.

## V5: a reqwest `http1_only` client takes `resp.upgrade()` from conformance (step 09-01)

Compile-checked only: `UpgradeClient::open` is built the way the CLI's `open_tunnel` is (`http1_only`, pinned CA, client identity, `resp.upgrade()`), and `cargo check -p overdrive-system-conformance --all-targets --features integration-tests` is green (`b9504a123e5fd7471662ed77`). It is first exercised against a server by the conformance tunnel files in step 09-02.

## O-wall after slice 09 (operator tunnel tests moved to conformance)

| Field | Value |
|---|---|
| Command | `cargo xtask metal run -- cargo nextest run -p overdrive-system-conformance --features integration-tests` |
| nextest run time (O-wall) | 570.43 s, 138 tests (Metal run `b9c0f5942eb4a29f55e1658b`) |

The moved tunnel tests ran in the CLI lane before, so total workspace work is unchanged; the conformance lane carries them now.

## Final O-wall at close-out (step 10-03)

| Field | Value |
|---|---|
| Command | `cargo xtask metal run -- cargo nextest run -p overdrive-system-conformance --features integration-tests --no-fail-fast` |
| Commit | `9d708e12bf887c9fd85b3df5f6a6c40e63008036` (only `.serena/project.yml` and the DES log dirty) |
| Host | native x86_64/KVM, guest kernel 7.0.0-48-generic |
| Tests | 138 run, 137 passed (30 slow), 1 failed, 0 skipped, 26 binaries (Metal run `442d30950538bec131909e94`) |
| nextest run time (O-wall) | 604.713 s |
| Failure | `vm_reclamation restart_orphan_terminal_row_is_byte_unchanged_after_reclamation`, not on the known-flake list. The row captured before reclamation predated the natural exit's terminal write. Passed alone in 18.16 s (run `ae320a459603175a72b6c527`). Surfaced in `close-out-accounting.md` |

Growth against the references: +60.6 s over the 544.072 s before slice 01 (+34.3 s over the 570.43 s after slice 09), for 138 tests against 43 before and 138 after slice 09. The test count equals the slice 09 count, so slice 10 added no conformance test; part of the difference from 570.43 s is the failing test's 58.8 s guest attempt and the load-dependent spread seen between full runs. Nothing else to flag; the final figure is one measurement of a loaded host, not a controlled benchmark.

The `nextest list` calls for the accounting check ran as `--exclusive` runs, because the ordinary-run grammar does not accept `nextest list`; each held the maintenance barrier for a compile and a listing and ran no test.
