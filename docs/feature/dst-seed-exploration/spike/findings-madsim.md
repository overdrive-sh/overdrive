# Spike: DST under madsim instead of an own seeded timeline driver (decision D2)

Verdict: DOESN'T-WORK at acceptable cost. Recommendation: keep D2 (own driver on tokio current_thread + paused time).

Kernel / substrate: metal, `Linux 7.0.0-38-generic x86_64`, rustc/cargo 1.95.0, `substrate=native`. This is a compile-feasibility probe (cargo check), no kernel behaviour is claimed.
Versions: madsim 0.2.34 (2025-10), madsim-tokio 0.2.30 (2024-10-04, last release; no release for ~14 months).
Probe: `spike-scratch/dst-madsim-feasibility/` (`01-build.sh`, `patches.sh`; logs in gitignored `out/`). `crates/` and root `Cargo.toml` untouched; the probe builds an rsync copy under `out/ws`.

## Why the probe is a copy, not a spike-local workspace

madsim works by every crate depending on `tokio = { package = "madsim-tokio" }`. `[patch.crates-io]` cannot do that (madsim-tokio is a different package name that itself depends on real tokio), and path deps keep inheriting the root workspace's `tokio` entry. The real change therefore edits root `Cargo.toml` `[workspace.dependencies] tokio` (one line) and every crate that names tokio keeps `tokio.workspace = true`. The probe applies exactly that one-line `sed` on the copy. Crates NOT under our control (axum 0.7, hyper 1, hyper-util, axum-server, tokio-rustls, tokio-util, tokio-stream, tower, h2, rtnetlink/netlink-sys/ethtool, libsql) keep depending on real tokio. madsim documents a forked `tokio-stream` patch only; nothing for the others.

## Predicted vs actual

Prediction: build fails with many errors concentrated in specific crates/deps. Actual: build fails at the first non-trivial dependency in the chain, so the error count is small but misleading (cargo does not compile dependents of a failed crate; each patch round exposes one more crate).

Control (same copy, real tokio, `cargo check -p overdrive-sim --lib --bins`): `exit=0`, 0 errors, 1m46s. So every madsim error below is attributable to madsim.

madsim (`RUSTFLAGS="--cfg madsim"`, tokio -> madsim-tokio, features = full):
```
exit=101
crates/overdrive-host/src/vmm.rs:51:23: error[E0432]: unresolved import `tokio::net::unix::pipe`: could not find `pipe` in `unix`
crates/overdrive-host/src/volume_backing.rs:125:39: error[E0425]: cannot find function `timeout_at` in module `tokio::time`
error: could not compile `overdrive-host` (lib) due to 2 previous errors; 5 warnings emitted
```
Compiled clean under madsim: overdrive-core, overdrive-reconcilers, overdrive-store-local (with 22 `deprecated function madsim_tokio::task::spawn_blocking: blocking function is not allowed in simulation` warnings: every redb call in `redb_backend.rs` / `observation_backend.rs` goes through `spawn_blocking`).

Round 2 (spike-only patches in `patches.sh`: stub the `pipe::Receiver` import with `DuplexStream`, replace `timeout_at`):
```
crates/overdrive-host/src/vmm.rs:557:43: error[E0599]: no function or associated item named `from_owned_fd` found for struct `DuplexStream`
```
This is not a missing helper. `pipe::Receiver::from_owned_fd` is the VMM stderr pipe read by the real tokio reactor. madsim has no fd reactor; real fd-based async I/O cannot be shimmed, only replaced.

I stopped patching here (timebox). `overdrive-gateway`, `-worker`, `-dataplane`, `-control-plane`, `-sim` were never reached by the compiler, so the error counts for them are static estimates below, not measured. `harness_determinism` could not be run (step 4 not reachable).

## madsim-tokio API surface vs what the slice uses (source: madsim-tokio 0.2.30 `src/lib.rs`, `sim/runtime.rs`)

| Area | madsim-tokio | Overdrive slice usage |
|---|---|---|
| `net` | replaced by `madsim::net` (simulated TCP/UDP with its own endpoint addressing; no `TcpSocket`, no `from_raw_fd`, no unix sockets, no `lookup_host` as tokio has them) | `TcpSocket::new_v4/from_raw_fd`, `TcpListener::bind/from_std`, `TcpStream`, `unix::pipe`, `lookup_host`: gateway, worker, dataplane, control-plane, host, sim |
| `time` | `madsim::time` (virtual); `timeout_at` missing; `pause`/`advance`/`start_paused` not part of it | `timeout`/`sleep`/`Instant` everywhere; `timeout_at` in host |
| `task` | `madsim::task`; `spawn_blocking` deprecated "not allowed in simulation" | `spawn_blocking`: 24 sites in store-local (all redb I/O), host, dataplane, control-plane (about 100 lines/38 files with `std::thread`) |
| `runtime` | `Builder`/`Runtime` shells; `Runtime::block_on` is `unimplemented!("blocking the current thread is not allowed in madsim")` | `Builder::new_current_thread()` + `block_on`: harness plus 20+ in control-plane, 7 in sim (the harness itself, `dst.rs`) |
| `fs`, `process`, `io::unix::AsyncFd`, `sync` | re-exported from REAL tokio (not simulated) | `fs` in core/host/worker/control-plane, `process::Command`, `AsyncFd` in host/dataplane/control-plane. These need a real tokio reactor which does not exist inside madsim's executor: runtime panics, not compile errors |
| `signal` | simulated | n/a |
| `tokio_util`, `tokio_stream`, `axum`, `hyper`, `axum-server`, `tokio-rustls`, `h2`, `tower` | not shimmed (real tokio; `tokio-stream` has a madsim fork) | 93 lines in 18 control-plane files use axum/hyper/rustls; `tokio_util` 29 lines; control-plane is 100k LOC of the 232k-line slice |

Other gaps unrelated to compile: aya/BPF (83 lines, 12 files in dataplane), rtnetlink/netlink-sys (real netlink sockets), libsql/redb (file I/O) are all real-OS and would need to be port-faked, which is the same `Sim*`-port work DST already does at the adapter boundary.

## Error / blocker classification

| Class | Where | Count | Cost class |
|---|---|---|---|
| Missing API in shim (`timeout_at`) | host | 1 measured | shim exists in spirit: patch call site (cfg-gated alternative) |
| Real-fd async I/O (`unix::pipe`, `AsyncFd`, `TcpSocket::from_raw_fd`) | host, dataplane, control-plane (about 7 sites) | 1 measured, ~6 estimated | blocked: needs a port trait or a cfg(madsim) stub |
| `Runtime::block_on` unimplemented | sim harness, dst.rs, ~30 sites in control-plane/gateway/worker tests | ~35 estimated | harness reshape: entry becomes `#[madsim::main]` style; every `new_current_thread().block_on` site must change |
| `spawn_blocking` forbidden | store-local (22 measured warnings), host, dataplane, control-plane | ~55 estimated | production code reshaped (redb off blocking pool) or cfg gate |
| Non-shimmed crates on real tokio types | control-plane (axum/hyper/axum-server/tokio-rustls/tokio-util) | ~120 lines / 20 files | blocked: type mismatches against madsim `net`, or exclude control-plane runtime from the sim build |
| Real fs/process/time in tests and invariants | many | n/a | runtime-only failures |
| Real time: `Instant::now`/`SystemTime::now` | 160+ lines in 11 crates | n/a | partly benefit: madsim intercepts libc clock/getrandom (enforces D3 for free), partly noise |

## Footprint estimate and the "production not shaped by simulation" rule

- Root `Cargo.toml` plus the transitive crates' feature lists change (1 line + a `cfg(madsim)` rustflags plumbing in `.cargo/config.toml`, a new CI lane and a new Lima/metal build variant).
- Production code is reshaped in at least: `overdrive-host` (VMM pipe reader, `timeout_at`), `overdrive-store-local` (all redb access via `spawn_blocking`), `overdrive-dataplane` (AsyncFd/TcpSocket), and the control-plane HTTP server. Gating any of these with `cfg(madsim)` is exactly what `.claude/rules/development.md` § "Production code is not shaped by simulation" forbids; the alternative is new port traits, which is a larger and different refactor than D2.
- Control-plane (the code DST most wants to exercise) cannot be made to run on madsim's simulated network without replacing axum/hyper, since they stay on real tokio.
- It also does not remove the work D2 plans: fault hooks, seed streams, typed schedules, trace digests and the corpus all remain; madsim only supplies executor ordering and virtual time, which `tokio` `start_paused` plus the driver already provide for the scenarios that have a schedule.
- Maintenance risk: madsim-tokio 0.2.30 targets tokio 1 as of 2024-10; the workspace is on tokio 1.52.

## Recommendation

Keep D2 (own seeded timeline driver on paused current_thread). Do not revisit before DISTILL. The one idea worth borrowing: madsim's libc interception of `clock_gettime`/`getrandom` is a stronger guard for D3 (no real time, no OS entropy) than reviewing for `Instant::now()`; a cheap lint or test (grep gate over the DST-reachable crates) is the equivalent under D2.

## Reproduce

`cargo xtask metal run -- spike-scratch/dst-madsim-feasibility/01-build.sh control|madsim|madsim-p1` then `cargo xtask metal pull spike-scratch/dst-madsim-feasibility/out/<mode>.log`.
