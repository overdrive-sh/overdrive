# ADR-0381 — DST seeds tokio's runtime RNG from the schedule stream; the workspace builds with `tokio_unstable`

## Status

**Accepted** (feature `dst-seed-exploration`; user ruling 2026-12-09: keep `tokio_unstable` and `Builder::rng_seed` for DST, without a separate build, the cfg applied workspace-wide through `.cargo/config.toml`). Interface contract: `docs/feature/dst-seed-exploration/feature-delta.md` § "Build contract". Evidence: `docs/feature/dst-seed-exploration/spike/findings-tokio-unstable.md` (V-7), `findings-paused-runtime.md`, `findings-settle.md`. Depends on ADR-0380.

## Context

tokio's unbiased `select!` picks its first branch from a per-thread generator that is re-seeded on every `block_on` from the runtime's seed generator, which defaults to OS entropy. Only `Builder::rng_seed` fixes it, and that method exists only under `--cfg tokio_unstable`. A control with an unbiased `select!` over two ready branches diverged between twin runs on stable tokio and did not with the cfg and the seed set. The paths the real `WorkflowEngine` and `ReconcilerRuntime` reach are `biased;` and were deterministic on stable; unbiased sites exist elsewhere in the control plane and the worker, and a scenario that reaches one needs the runtime seeded.

`tokio_unstable` is a `--cfg` rustc flag, not a Cargo feature: it applies to every crate of the build that sets it, so the question is what it does to code that calls no unstable API. Read in tokio 1.52.1 (the `Cargo.lock` pin; the workspace enables tokio `full`, and no crate in the lock graph enables `tracing`, `io-uring` or `taskdump`):

- Every runtime option the cfg adds defaults to the stable behaviour: timer flavour `Traditional` (`runtime/builder.rs:340`), eager driver hand-off off (`:343`, checked at `scheduler/multi_thread/worker.rs:645`), unhandled-panic policy `Ignore` (`:332`), task hooks `None` (`:317-320`).
- The cfg-gated alternative timer, io-uring paths and task dump are reachable only through an unstable builder method or a cargo feature the lock graph does not enable.
- Two layout-level differences exist and no behavioural one: each task carries a `&'static Location` (`runtime/task/core.rs:159-160,270`), and the poll path tests an empty hook `Option` (`scheduler/current_thread/mod.rs:818-828`, `multi_thread/worker.rs:670-679,747-756`).
- Other crates in the lock graph do not change behaviour on the cfg: `tokio-util`, `tokio-stream` and `tokio-macros` name it only in docs, tests and lint metadata.

Setting the cfg per invocation was also measured (V-7): `--config build.rustflags` is silently ignored, because `.cargo/config.toml` defines `target.<triple>.rustflags` (mold); `target.'cfg(unix)'.rustflags` is joined with the triple's flags and keeps mold; `RUSTFLAGS` replaces every configured flag. The metal runner's ordinary-command grammar accepts no direct form that carries the flag.

## Decision

DST seeds tokio's runtime RNG from the schedule stream, and the workspace builds with `--cfg tokio_unstable` on unix, set once in `.cargo/config.toml` (`target.'cfg(unix)'.rustflags`) with the cfg declared in the root `unexpected_cfgs` check-cfg. The harness builds each scenario's runtime with `Builder::rng_seed` from the schedule's materialised `runtime_rng_seed` (ADR-0388), in a line compiled only under `cfg(tokio_unstable)`. Only DST calls an unstable tokio API; no production source changes. The `dst` binary carries a compile-time guard against a build that lost the cfg (a `RUSTFLAGS` override). There is no separate build line, target directory or runner entry.

## Alternatives considered

- **Stable tokio only, with the settle rule and the twin check.** Rejected as the contract: the settle (ADR-0380) keeps the unbiased `select!` sites a scenario reaches from having two ready branches at one poll, but it does not make poll order reproducible where a case escapes it (V-8: `rng_seed` 0/100 mismatches on the strict trace with the settle on or off). A scenario that reached an unbiased site would fail the twin check with no remedy short of a code change.
- **`tokio_unstable` for a sim-only build** (`cargo --config "target.'cfg(unix)'.rustflags=[...]" run … --target-dir …`, or the same behind an xtask subcommand). Rejected: it needs a separate cargo line the metal grammar refuses, so a wrapper subcommand and a runner whitelist entry; a second target directory and CI cache key; a runtime probe for the cfg; and a nextest slow-timeout override for the cold build in the cross-process test. All of it exists to keep a cfg that changes no production behaviour out of production.
- **Make the production `select!` sites `biased;`.** Rejected: it shapes production code for the simulation (`development.md` § "Production code is not shaped by simulation"), and several sites race work against cancellation, where order is a production choice.
- **`--config build.rustflags` or `RUSTFLAGS` in an alias or the grammar.** Rejected: measured to be ignored, respectively to replace the configured rustflags and drop mold.
- **madsim.** Rejected in ADR-0380.

## Consequences

- Production binaries are compiled with the cfg. Measured by reading, not running: no default changes (Context); each task is one pointer larger. The first build after the change recompiles the workspace once.
- `cargo dst` stays the alias `run -p overdrive-sim --bin dst --`; `cargo run -p overdrive-sim --bin dst` is the form the metal grammar accepts; default-lane and cross-process tests build and run with the same cfg as the binary, so digests need no per-configuration caveat and the cross-process test uses `CARGO_BIN_EXE_dst`.
- `.cargo/config.toml` is the one place the flag is set. `RUSTFLAGS` in the environment drops it silently, which is why the `dst` binary fails to compile without it. Nothing else in the repository sets `RUSTFLAGS`.
- The cfg applies to `cfg(unix)` targets only. The BPF crate builds for `bpfel-unknown-none` and is not unix; DST is Linux signal (feature-delta § "Build contract").
- A tokio upgrade can change what the cfg does; the Context readings are pinned to 1.52.1 and are re-done against the new source when the pin moves.
