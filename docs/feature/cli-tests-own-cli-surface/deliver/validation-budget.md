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
