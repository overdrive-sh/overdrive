Attempt 1 (run 20261224T224518.735528419Z-3790219, metal run 7d9be82d4ef2741008fcf973) was BLOCKED before any claim was exercised: `serve` refused to start with
"shared guest-network startup probe refused reason=guest_network.probe cause=guest flow forwarder operation failed" (runs/20261224T224518.735528419Z-3790219/serve-1.log).
Cause found on the box (read-only inspection): the `ovd_fwd` module was not loaded and no recorded copy existed for the running kernel
7.0.0-48-generic (the host had been upgraded from -44; `infra/metal/README.md` states a kernel with no recorded copy boots without the module).
Host prerequisite steps run afterwards (not part of the claim): `cargo xtask metal run -- cargo xtask guest-kit-prepare` (run 0adf3d9a31b4f85fa9aa8517)
and `cargo xtask metal run --exclusive -- cargo xtask kmod-load` (run dab3416dd80ebbf56c51b75b; "recorded .../7.0.0-48-generic/ovd_fwd.ko ... loaded").
The harness files of attempt 1 (run.log, verification.yaml, dirty-*) are copied here because attempt 2 overwrites evidence/run.log and evidence/verification.yaml.
