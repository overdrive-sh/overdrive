# V-7 findings: building `dst` with `--cfg tokio_unstable` without touching production builds

Verdict: **WORKS, with two corrections to the hypothesis and one metal-grammar gap that needs a ruling.**

Kernel/host: Linux 7.0.0-44-generic x86_64, `substrate=native`, cargo/rustc 1.95.0, mold present
(run 273f5da4dbf30657f24bb1c3; probe in `spike-scratch/dst-tokio-unstable/`, script `run.sh`).

## Corrections to the hypothesis

1. `--config build.rustflags=[...]` is silently ignored on Linux. `.cargo/config.toml:46-50` defines
   `[target.x86_64-unknown-linux-gnu] rustflags` (mold), and cargo uses `target.<triple|cfg>.rustflags` in
   preference to `build.rustflags`. Measured on tokio's rustc line:
   - case A `--config build.rustflags=['--cfg','tokio_unstable']`: `link-arg=-fuse-ld=mold` only. **cfg absent.**
   - case B `--config target.x86_64-unknown-linux-gnu.rustflags=[mold, cfg]`: both present (works, but must restate mold and names one triple).
   - case C `--config "target.'cfg(unix)'.rustflags=['--cfg','tokio_unstable']"`: `--cfg tokio_unstable link-arg=-fuse-ld=mold`.
     `target.<cfg>` flags are joined with `target.<triple>` flags, so mold is kept and no triple is hard-coded. **Use this form.**
   - `RUSTFLAGS` env replaces every config rustflag (documented cargo behaviour, drops mold). My case D capture was broken
     (stderr redirect order), so it is not measured here.
   The ADR text "a `--config build.rustflags` argument" is wrong; it must say `target.'cfg(unix)'.rustflags`.
   Form A fails silently (builds fine, no cfg), which is why the binary's refuse-to-start probe is load-bearing.
2. A separate target dir is not needed to avoid thrashing the default tree; it is still right for CI cache keys and artifact size.
   Measured: after a cfg build into the default dir, a plain `cargo check -p overdrive-sim --bin dst` printed 0 `Compiling`
   lines (rustflags are in the unit metadata hash, so both variants coexist). Also 0 after a cfg build into a separate dir.

## Pasted output

```
== case A_build.rustflags            tokio flags seen: link-arg=-fuse-ld=mold
== case B_target.triple.rustflags    tokio flags seen: --cfg tokio_unstable link-arg=-fuse-ld=mold
== case C_target_cfgunix             tokio flags seen: --cfg tokio_unstable link-arg=-fuse-ld=mold
== real dst bin, form C, separate target dir
exit=0   Finished `dev` profile in 1m 33s
tokio flags: --cfg tokio_unstable link-arg=-fuse-ld=mold
overdrive-sim crate flags: --cfg tokio_unstable
== cache isolation
normal recheck #1 Compiling lines: 0
normal recheck after cfg build, Compiling lines: 0
normal recheck after SHARED-dir cfg build, Compiling lines: 0
-- cargo dst-a  (alias with --config before `run`, form C)
tokio_unstable=ON twin-equal 100/100, differs-across-seeds 100/100
-- cargo dst-b  (alias, form A)
tokio_unstable=OFF (cfg did not reach this build)
-- probe without cfg (control)
tokio_unstable=OFF (cfg did not reach this build)
```

The probe builds two current-thread runtimes with `Builder::rng_seed(RngSeed::from_bytes(seed))` and runs 64 unbiased
`select!`s over two ready branches: identical choice sequences for the same seed (100/100), different across seeds (100/100).
Same-seed `rng_seed` needs the cfg on tokio itself: `tokio-1.54.1/src/runtime/builder.rs:1462` (`pub fn rng_seed`, in a
`cfg_unstable!` block) and `runtime/mod.rs` re-exports `RngSeed` under the same cfg; the real `dst` build confirmed the cfg
reaches tokio and overdrive-sim (global per build, as the ADR says). Not measured: `check` was used for the real crate
(`dst` was not linked or run); `control-plane` was not used as the unaffected-tree witness (overdrive-sim was).

## Working invocations

- Alias (root `.cargo/config.toml`, replaces the current `dst` alias; verified as an alias form in the spike):
  `dst = ["--config", "target.'cfg(unix)'.rustflags=['--cfg','tokio_unstable']", "run", "-p", "overdrive-sim", "--bin", "dst", "--target-dir", "target/dst-build", "--"]`
  Alias expansion with leading global `--config` works (dst-a above).
- Local, CI, lefthook: `cargo dst <args>` (lefthook/CI call the alias; CI caches `target/dst-build` under its own key).
  Direct: `cargo --config "target.'cfg(unix)'.rustflags=['--cfg','tokio_unstable']" run -p overdrive-sim --bin dst --target-dir target/dst-build -- <args>`.
- Metal: **no ordinary form works today.** `infra/metal/bootstrap.sh` `validate_ordinary_command`: the subcommand must be one of
  build|check|clippy|fmt|test --doc|nextest run|xtask <closed list>|run (so `cargo dst`, an alias, and `cargo --config ...`,
  where the subcommand slot holds `--config`, both hit `unsupported_ordinary_command`); `--config` after the subcommand is
  `execution_override_refused` (lines ~288-291); the `env` prefix allows only OVERDRIVE_BPF_NATIVE, RUST_BACKTRACE, RUST_LOG,
  NEXTEST_PROFILE, PROPTEST_*, QUINT_* (no RUSTFLAGS/CARGO_*); `cargo run -p overdrive-sim --bin dst` is accepted but then builds
  WITHOUT the cfg and the binary refuses to start. (Read from source; the refusals were not run, since a hook blocked piping the metal output.)
  Only `bash spike-scratch/<dir>/<name>.sh` bypasses it, and only for spikes (this spike ran that way).

## Constraints that change ADR-0381

1. Replace "`--config build.rustflags`" with `--config "target.'cfg(unix)'.rustflags=['--cfg','tokio_unstable']"`.
2. The separate target dir is for CI cache key / size, not to protect the default tree.
3. User ruling needed for metal (ADR fallback already says so). Cheapest correct option: add a `dst` subcommand to the xtask
   whitelist in `validate_ordinary_command` whose implementation execs the cargo line above (xtask only shells out to cargo; no
   `overdrive-*` dep, consistent with development.md's decision test). Alternatives: whitelist an env key such as
   `CARGO_ENCODED_RUSTFLAGS` (rejected: it replaces mold and widens the grammar), or a workspace-wide cfg (user already rejected).
4. Keep the refuse-to-start probe: the wrong-form failure (A) is a silent success.
