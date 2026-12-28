# Feature-Delta — dst-seed-exploration (DESIGN)

> Interface contracts only: the public and cross-crate surface of `overdrive-sim`, persisted and wire formats, CLI surface, invariants. Private structure is the crafter's. Decisions: ADRs 0390–0403 and ADR-0404. Rulings and validation items: `design/wave-decisions.md`.

## `[REF]` Scope and shape of the change

`crates/overdrive-sim` (`crate_class = "adapter-sim"`) is the only crate whose public surface changes, plus deletions from its catalogue and new default-lane tests in the crates that own moved checks. One production behaviour changes, in `overdrive-control-plane`: the workflow engine's terminal publication order and in-place retry of journal appends (§ "Workflow terminal publication", ADR-0403 and ADR-0404; user rulings 2026-12-11 and 2026-12-17); no other production crate changes behaviour. The `dst` binary stays the one entry point behind `cargo dst`.

Contract shapes (design principle 12), non-obvious rows:

| Component | Shape | Universe / mechanism |
|---|---|---|
| Schedule planning | pure function | `Harness::plan(RootSeed, Invariant) -> ScheduleFile`; no I/O, no clock |
| Schedule execution | bounded-change | mutates only the scenario's own world and trace sink; no filesystem write outside the scenario's own temporary directory (§ "Timeline semantics" rule 5) |
| Failure-file, summary and Quint-module writers | bounded-change | write only under `$CARGO_TARGET_DIR/dst/` |
| `--replay` | unbounded-preservation of the file | reads the file; on its own failure writes the normal failure artifacts |
| Quint spawn | bounded-change | spawns `quint test` over modules under `target/dst/quint/`; only in the `dst` binary target |

## `[REF]` Seed streams and run-time draws (ADR-0392)

```rust
/// One run's root seed. Display/FromStr are the decimal u64.
pub struct RootSeed(u64);
impl RootSeed {
    pub const fn new(seed: u64) -> Self;
    pub const fn get(self) -> u64;
    /// Seed `index` of a sweep. Pure.
    pub fn sweep_seed(sweep_root: RootSeed, index: u64) -> RootSeed;
}
```

One derivation serves every label: SHA-256 over the root seed, the name and the kind, each length-prefixed.

- Scenario stream: `ChaCha8Rng::from_seed(derive(root, Invariant::as_canonical(), kind))`, `kind ∈ {"schedule", "faults", "workload", "ids"}`.
- Sweep seed *i*: the first eight bytes (little-endian) of `derive(sweep_root, "dst-sweep", decimal(i))`.

Streams exist only inside `Harness::plan`. Every value a run needs beyond the schedule rows is drawn there once and written into the schedule's `[draws]`: `entropy_seed` (from `workload`), `ids_seed` (from `ids`), `runtime_rng_seed` (from `schedule`), and, for the cluster scenario, `gossip_delay_ms` (from `faults`). A run builds its entropy as `SimEntropy::new(entropy_seed)` and its id source from `ids_seed`, and draws from nothing else.

`SimEntropy::new(seed: u64)` stays; its generator changes from `StdRng` to `ChaCha8Rng`.

`SimClock::new()` starts its wall clock at a fixed constant epoch and reads no real time. Its monotonic `Instant` anchor (`clock.rs:73`) is still taken from `Instant::now()`; it is an opaque base that logical elapsed time is added to, and no trace event renders an `Instant` or a value derived from the anchor (event details use logical time only, see § "Trace digests").

Dead seed removal (single cut): `SimObservationStore::single_peer(node_id: NodeId)` loses its `seed` parameter and dead field; observation `PeerState` loses its seed parameter; `SimObservationClusterBuilder::seed(u64)` is removed and nothing replaces it. The gossip delay is the builder's existing delay setting, supplied from `draws.gossip_delay_ms`.

## `[REF]` Timeline driver and scenario semantics (ADR-0390)

```rust
impl Harness {
    pub const fn new() -> Self;
    pub const fn only(self, invariant: Invariant) -> Self;
    /// Pure. The schedule the seed plans for one scenario.
    pub fn plan(seed: RootSeed, invariant: Invariant) -> ScheduleFile;
    /// Plan and execute every selected scenario; one paused current_thread runtime for the call.
    pub fn run(self, seed: RootSeed) -> Result<RunReport, HarnessError>;
    /// `run` plus the twin check (§ "Twin comparison surface").
    pub fn run_twinned(self, seed: RootSeed) -> Result<TwinnedReport, HarnessError>;
    /// Execute one stored schedule (no planning). Never spawns Quint.
    pub fn replay(file: &ScheduleFile) -> Result<RunReport, HarnessError>;
}
```

`Harness::run` takes `RootSeed` (it took `u64`). The shared three-host build is removed; each scenario builds the world it needs.

Runtime: `Builder::new_current_thread().enable_all().start_paused(true)` with one blocking-pool thread (`max_blocking_threads(1)`), so a scenario that binds a loopback socket or touches a file finds the I/O driver and a single blocking completion order (tokio feature `test-util` in `overdrive-sim`'s `[dependencies]`); `rng_seed(runtime_rng_seed)` in a line compiled only under `cfg(tokio_unstable)` (ADR-0391).

Timeline semantics:

1. A run executes a schedule: rows at logical offsets `at`, ordered by `(at, file order)`.
2. For each row the driver advances the paused tokio clock to `at`, ticks the world's `SimClock` by the same delta, **settles**, applies the row, **settles**, appends trace events, then runs the scenario's safety checks.
   - **Settle rule.** To settle is to run the runtime until no task can make progress, before the next advance or row. The primitive is `tokio::time::sleep(Duration::from_nanos(1)).await` in the driver's future on the `start_paused` `current_thread` runtime. tokio rounds the deadline up to its 1 ms timer granularity (`runtime/time/source.rs:19`), so each settle advances tokio virtual time by at least 1 ms. It is placed after each clock advance and after each row apply, so a timer arm is never ready together with an event arm. The paused clock auto-advances only when the scheduler parks with no runnable task, no deferred wake and no pending wake, so the sleep resolves only once the runtime is idle (tokio 1.52.1 `src/runtime/time/mod.rs:259-274`, `src/runtime/scheduler/current_thread/mod.rs:390,796-807`; full reading in `spike/findings-paused-runtime.md` § "Settle barrier"; measured in `spike/findings-settle.md`). The barrier covers in-runtime tasks (ready tasks, wake chains) and `spawn_blocking` (an in-flight blocking task inhibits auto-advance, `runtime/blocking/schedule.rs:25,47`); it does not cover OS threads or I/O whose peer runs outside the runtime, so every socket peer and every blocking job a scenario starts runs inside the runtime (rule 5), and it does not run ahead to a tokio timer further out, so a scenario holds no tokio timer other than the settle. The settle makes the intended schedule deterministic; it does not replace `rng_seed` (§ "Build contract"). Consequence: a `SimClock` timer branch and a row-fed event branch of one `select!` are never ready at the same poll, so the unbiased `select!` sites the gateway scenarios reach (`overdrive-gateway/src/application.rs:512,1231,2125`, `overdrive-sim/src/adapters/gateway.rs:528,1602`) do not race. Validation item V-8 (done: control 95/100 twin mismatches without the settle between tick and event, 0/100 with it).
3. The fault phase ends at the `heal` row. The heal phase advances one scenario tick at a time up to the scenario's liveness bound and runs the liveness check after each tick.
4. A safety violation ends the scenario at once. `InvariantResult.tick` is the 0-based ordinal of the row at which it was observed; for a liveness failure it is the number of heal ticks consumed.
5. **Real I/O is allowed where it cannot change a seeded outcome** (`.claude/rules/testing.md` § "Real I/O is allowed in DST when it cannot change a seeded outcome"). A scenario never reads wall-clock time or OS entropy and never sleeps on tokio time except through a paused-clock advance. A real operation (a loopback socket, a file) is allowed unless its order, timing or result can differ between two runs of one seed in a way the scenario observes. It cannot be allowed when: (a) wall-clock time or OS entropy enters; (b) a timer or timeout races I/O whose completion the runtime cannot see, including a `timeout` wrapped around real blocking I/O on the paused clock; (c) several real operations complete in an order the seed does not control and the scenario observes it; (d) a run-specific value (a temporary directory name, a process id, an OS-chosen port, a path) reaches a trace event or a traced error.
   - **Conditions for a scenario that uses real loopback sockets** (spike `spike/findings-loopback.md`, Linux 7.0.0-48, tokio 1.52.1): (1) the timeline runtime enables I/O (`enable_all()`); (2) no tokio deadline of 1 ms or less races real I/O: every deadline is a `Clock` port sleep driven by `SimClock::tick`; (3) every socket peer runs inside the runtime, never on an OS thread; (4) small writes set `TCP_NODELAY`, or each message is written once; (5) a scenario observes only after the I/O-woken task has run: two settles per hop, or a bounded poll until the expected state. Not shown by the spike: the ksoftirqd deferral path (softirq loop over 10 restarts or 2 ms, `net_rx_action` budget exhaustion) was not provoked, RPS was not checked on the host, and one kernel was tested; the twin check (ADR-0396) is the standing guard against a divergence this leaves open. Real loopback always delivers, so seeded runs inject no network fault (partition, loss, delay, reset) on the gateway path; lifting that is tracked in [#420](https://github.com/overdrive-sh/overdrive/issues/420).
   - **Conditions for a scenario that uses real files** (the gateway certificate files and the volume launch path): (1) one blocking-pool thread on the timeline runtime (above), so the completion order of blocking file work is the order it was started in, and the settle covers it; (2) no file path appears in a trace event or a traced error; (3) any directory listing that can reach the trace is sorted first. Residual: disk errors (EIO, ENOSPC) are not seed-explorable on these paths; a disk-fault class would be a separate proposal.
6. **The driver owns ticking.** The world's `SimClock` moves only through the driver's advances (row offsets and heal ticks). A scenario spawns no ticker task, runs no loop that ticks `SimClock` itself, and holds no clock of its own; every owner tick (a reconcile pass, a convergence tick, a sweep) is the world's response to a driver advance, one owner tick per elapsed owner tick period, awaited to completion before `advance` returns. The scenario's owner tick period is its `HEAL_TICK`; its "ticks until X" bounds (`MAX_TICKS_*`, `CONVERGENCE_TICK_BUDGET`) become its `LIVENESS_BOUND_TICKS` counted in heal ticks. A wait for an owner state (an alloc reaching `Running`) is a heal-phase liveness check or a row placed later on the timeline, never a loop inside `apply` that ticks the clock until the state appears.

Every scenario provides a closed row type (workload rows, fault rows, `heal`), its declared fault classes, a pure workload planner, a fault-phase length, a liveness bound, `apply`, safety and liveness checks, and trace emission including the mandatory final-state event. A scenario with a spec also declares its spec binding on its effect vocabulary and records spec steps (§ "Quint trace validation"). This is the capability set, not an API.

### In-memory stores for scenarios (ADR-0390)

The in-memory store is chosen for cost and for determinism by construction, not because real I/O is forbidden (rule 5): the nightly sweep runs thousands of seeds, and a real redb store multiplies per-seed creates and fsyncs by that count. A scenario whose property depends on redb semantics (reopen and recovery, the boot-validation walk refusing a malformed envelope, fsync, snapshot export) uses a real redb store. None of the scenarios below does: each reaches the intent store only through the `IntentStore` trait (the scenario's own `put` and `delete`, and whatever the production allocator and runtime read through it), never reopens it, and asserts only on observation rows, owner actions and held state.

| Scenario | Uses the intent store for | Depends on redb semantics | Store |
|---|---|---|---|
| `terminal-contention-converges` (#27) | the allocator's input; no intent assertion | no | in-memory |
| `exit-event-observable-outcome` (#26) | the submitted job's intent | no | in-memory |
| `workload-gc-orphan-converges`, `workload-gc-resubmit-creates-fresh` (#28, #29) | submit (`put`), orphaning (`delete`), resubmit (`put`) through the trait | no | in-memory |
| `svid-running-set-holds-valid-svid` (#36) | the `AppState` field only; nothing asserts on it | no | in-memory |
| `gateway-application-generation-lifecycle-is-safe`, `gateway-application-shutdown-converges` (#42, #43) | the `api` Service record and the Route intent the owner relists (`declare_workload`, the owner's own reads), through the trait; `restart-owner` rebuilds the owner over the same store object and never reopens it | no | in-memory |

Pinned surface (the one new public item):

```rust
impl LocalIntentStore {
    /// A `LocalIntentStore` over redb's `InMemoryBackend`. Same `entries` table, same
    /// boot-validation walk (over an empty table), same envelope codec, same `watch`, same
    /// `IntentStore` behaviour as `open`; nothing is created on disk and the contents end
    /// with the value. The diagnostic path the store names in `health.startup.refused`
    /// is the literal `<in-memory>`.
    pub fn open_in_memory() -> Result<Self, IntentStoreError>;
}
```

`overdrive-store-local` is the owner (the private `Inner` is built there). The error type is the existing `IntentStoreError`, mapped through the same `map_database_error` / `map_transaction_error` / `map_commit_error` functions as `open`; the variants are unchanged. The scenario passes `PathBuf::from("<in-memory>")` as `AppState`'s `intent_redb_path` (plain data, diagnostics only).

The runtime constructor already exists: `ReconcilerRuntime::new(data_dir: &Path, view_store: Arc<dyn ViewStore>)` takes `Arc::new(SimViewStore::new())`; the scenarios stop calling `new_with_redb_view_store_for_test`. No new runtime constructor. `new` still creates and canonicalises `data_dir` and discards the result, so a scenario passes `std::env::temp_dir()` (an existing directory the runtime never writes); it creates no tempdir and the run touches no file. `gateway_application` and `volume_launch` are decided in § "Seed-dependent workload rows (the remaining scenarios)" below (the intent store converts as in the table above; their remaining `TempDir` holds real files under the file conditions of § "Timeline semantics" rule 5). `vm_reclamation` and `guest_activation_bound` are outside this pin.

### Build contract (ADR-0391)

- The workspace builds with `--cfg tokio_unstable` on unix. `.cargo/config.toml` gains (slice 1):

  ```
  [target.'cfg(unix)']
  rustflags = ["--cfg", "tokio_unstable"]
  ```

  It sits beside the existing `[target.<triple>]` mold entries; `target.<cfg>` and `target.<triple>` rustflags are joined, so mold is kept (V-7). It is `target.'cfg(unix)'.rustflags`, not `build.rustflags`: cargo ignores `build.rustflags` when any `target.*.rustflags` matches (V-7). Only DST calls an unstable tokio API (the `rng_seed` line above); no other source changes.
- **Invocation.** `cargo dst` stays the alias `dst = "run -p overdrive-sim --bin dst --"`. On metal: `cargo xtask metal run -- cargo run -p overdrive-sim --bin dst -- <args>`, a form the ordinary grammar already accepts (the `run` package-and-bin row of `.claude/rules/testing.md`). There is no xtask subcommand, no runner entry, no separate target directory and no extra cargo flag.
- **Guard.** The `dst` binary's source carries `#[cfg(not(tokio_unstable))] compile_error!(…)`, so a build that lost the cfg (a `RUSTFLAGS` override, which replaces every configured rustflag) fails to compile instead of running unseeded. It is the only guard; there is no runtime probe.
- **check-cfg.** `cfg(tokio_unstable)` is declared known in the root `Cargo.toml` `[workspace.lints.rust]` `unexpected_cfgs` entry (`check-cfg = ['cfg(tokio_unstable)']`), lands in slice 1: `overdrive-sim` inherits `[lints] workspace = true` and cannot carry its own lint table.
- **Scope of the cfg.** `cfg(unix)` targets: the BPF object builds for `bpfel-unknown-none`, which is not unix. No `RUSTFLAGS` is set anywhere in the repository (`xtask`, `ci.yml`, `infra`, hooks), so nothing drops the entry today.
- **Where it runs.** DST is Linux signal: `overdrive-sim` depends on `overdrive-control-plane` and so on `overdrive-dataplane`, whose `build.rs` is Linux-gated, and a macOS host build is a different configuration. No lefthook step runs DST (ADR-0400): the nightly and the dispatched CI `dst` job run it on Linux, and a developer runs it by hand through `infra/hooks/linux-run.sh cargo run -p overdrive-sim --bin dst -- …` (metal when `.env` sets `OVERDRIVE_METAL_TARGET`, else Lima). Bare `cargo dst` on a macOS host is not a gate signal, as with `cargo check`.
- The artifact directory is `$CARGO_TARGET_DIR/dst/`; the build uses the workspace's normal target directory and cache key.
- **Every build has the cfg, so every `Harness` run is seeded**: the default-lane tests, the cross-process test and the `dst` binary compile the same `rng_seed` line and run the same seeded runtime. The corpus test and the determinism tests (obligation 1) still hold because of the settle rule (§ "Timeline semantics" rule 2), which keeps every unbiased `select!` a scenario's world reaches from having two ready branches at one poll; the runtime seed fixes the remaining unbiased-`select!` poll order. The settle makes the intended schedule deterministic; the seed makes the rest reproducible; neither replaces the other (ADR-0391).

## `[REF]` Fault vocabulary, planning and heal (ADR-0394, ADR-0395)

### Classes (closed vocabulary; `FaultClass`)

```rust
/// A fault class. Public at `overdrive_sim::FaultClass` (crate root re-export).
pub enum FaultClass { /* one variant per row of the table below, in the table's order */ }
impl FaultClass {
    /// Every class, in declaration order (the table's order). The planner's `match` over `FaultClass` has no wildcard arm.
    pub const ALL: [FaultClass; 17];
    /// The kebab-case class name in the table below.
    pub const fn as_str(self) -> &'static str;
}
```

`FaultClass::ALL` is the one enumeration: the planner's heal order, the schedule-file `fault-` ops (§ "Row `op` names") and the per-scenario declarations all derive from it. A new class is a new variant; the compiler then flags every `match`. (Seventeen classes today; the array length is part of the type, so adding a class changes it.)

| Class | Hooks it fires | Parameters (drawn from `faults`) | Clearing form |
|---|---|---|---|
| `gossip-partition` | `SimObservationCluster::partition(a, b)` (symmetric: one unordered pair of peers) | the pair | `repair`, `heal_all` |
| `gossip-loss` NEW | `lose_pending` | a directed link; a count | `heal_all` re-offers the withheld deliveries |
| `gossip-reorder` NEW | `reorder_pending` | a directed link; a count | none: acts once on the deliveries pending at the call |
| `gossip-stall` NEW | `stall` | one node | `unstall`, `heal_all` |
| `observation-write-failure` | `SimObservationStore::inject_write_failure`, `inject_alloc_lifecycle_write_failure` | error kind from a closed set; count | `clear_write_failures` |
| `observation-read-failure` | `inject_alloc_status_rows_failure`, `script_service_rows_read_failure`, `script_alloc_status_rows_read_failure` | error kind; count | `script_*(false)`; NEW `clear_alloc_status_rows_failures` |
| `clock-wall-step-back` | `SimClock::step_wall_clock_back` | `by`, whole seconds in `1..=max_back` | none (one-off jump) |
| `driver-stop-failure` | `SimDriver::script_stop_failure` | reason from a closed set | `script_stop_failure(None)` |
| `driver-start-rejection` | `SimDriver::script_next_start_rejection` | reason | one-shot; `script_next_start_rejection(None)` |
| `driver-exit` | `SimDriver::inject_exit_after` | delay | one-shot, self-clearing |
| `vmm-fault` | `SimVmm::inject_create_failure` (one-shot: armed for the next `create`, cleared when consumed), `inject_exit`, `exit_process`, `kill` | target process slot | NEW `clear_create_failure`; the others self-clear |
| `journal-fsync-failure` | `SimJournalStore::inject_fsync_failure` | none | `clear_fsync_failure` |
| `view-store-fsync-failure` | `SimViewStore::inject_fsync_failure` | none | `clear_fsync_failure` |
| `dataplane-update-failure` | `SimDataplane::script_update_service_failure` (a FIFO: each `update_service` call consumes one entry and returns it as `Err` without changing the map) | count | NEW `clear_update_service_failures` (an unconsumed entry has no other clearing form); consumed entries self-clear |
| `volume-backing-fault` | `SimVolumeBacking::fail_next_command`, `hold_claim`, `drain`, `pause_ensure_after_create`, `resume_ensure`, `node_reboot` | none | `drain`, `resume_ensure`; one-shots self-clear |
| `vm-host-fault` | `SimVmHostState::script_kill_scope_failure`, `script_discard_artifacts_failure`, `script_observe_failure` (FIFO queues, consumed one per call). `inject_probe_fault` is not fired by the class (it is a boot gate no scenario world calls); the hook is one-shot (armed for the next `probe`, consumed by it) | error kind | NEW `clear_scripted_failures` |
| `gateway-fault` | `SimConnectHold::hold`/`release`; `SimGatewayConnectDataplane::fail_next(operation, error)` (FIFO per operation; `fail_next(Probe)` fires once per boot, so only #42 draws it); `SimGatewayRelay::fail_next_public_arm`, `fail_next_upstream_arm` | operation and error from closed sets | `release` (row op `fault-gateway-connect-release` in the timeline, and `heal`); one-shots self-clear |

`SimVmm::clear_create_failure` empties the `create_fault` slot whichever `inject_*` form armed it; the class fires only the one-shot form, and the persistent confinement and persistent-create forms are not part of any class.

NEW clearing hooks (sim-only, public, `&self`, return nothing; named `clear_*` on the adapter that owns the state they clear): `SimObservationStore::clear_alloc_status_rows_failures`, `SimVmm::clear_create_failure`, `SimVmHostState::clear_probe_fault` (meaningful only for an armed, unconsumed fault; the hook is one-shot), `SimVmHostState::clear_scripted_failures` (empties the three queues), `SimDataplane::clear_update_service_failures` (empties the queued update failures; ruling 2026-12-09). Each restores the adapter to its behaviour before the matching injection. They are covered by the user's ruling that persistent classes get sim-only clearing counterparts. Consumers: #26, #28, #29, #36 (read failures), #44 to #46 (create failure), #39 (`clear_scripted_failures`), #24 (`clear_update_service_failures`). `clear_probe_fault` has no scenario consumer (U-4 dropped the probe fault from #39); it is kept under the standing ruling and is covered by its own hook-contract test.

### Row `op` names (persisted; ruling 2026-12-09)

A row's `op` is a closed kebab-case name. The schedule file's row enum is the union of the scenario's workload ops, the fault ops of its declared classes, and `heal` (§ "Schedule file"). Pinned:

- `heal`: the one heal row.
- Fault ops start with `fault-`; no other op does. The ops of each class:

| Class | Fault ops (fields are the hook's arguments) |
|---|---|
| `gossip-partition` | `fault-gossip-partition` (`a`, `b`) |
| `gossip-loss` | `fault-gossip-loss` (`from`, `to`, `messages`) |
| `gossip-reorder` | `fault-gossip-reorder` (`from`, `to`, `window`) |
| `gossip-stall` | `fault-gossip-stall` (`node`) |
| `observation-write-failure` | `fault-observation-write-failure`, `fault-observation-alloc-lifecycle-write-failure` |
| `observation-read-failure` | `fault-observation-alloc-status-rows-failure`, `fault-observation-service-rows-read-failure`, `fault-observation-alloc-status-rows-read-failure` |
| `clock-wall-step-back` | `fault-wall-clock-step-back` (`by_s`) |
| `driver-stop-failure` | `fault-driver-stop-failure` |
| `driver-start-rejection` | `fault-driver-start-rejection` |
| `driver-exit` | `fault-driver-exit` (`delay_ms`) |
| `vmm-fault` | `fault-vmm-create-failure`, `fault-vmm-inject-exit`, `fault-vmm-exit-process`, `fault-vmm-kill` |
| `journal-fsync-failure` | `fault-journal-fsync-failure` |
| `view-store-fsync-failure` | `fault-view-store-fsync-failure` |
| `dataplane-update-failure` | `fault-dataplane-update-failure` (`count`) |
| `volume-backing-fault` | `fault-volume-backing-fail-next-command`, `fault-volume-backing-hold-claim`, `fault-volume-backing-drain`, `fault-volume-backing-pause-ensure-after-create`, `fault-volume-backing-resume-ensure`, `fault-volume-backing-node-reboot` |
| `vm-host-fault` | `fault-vm-host-kill-scope-failure`, `fault-vm-host-discard-artifacts-failure`, `fault-vm-host-observe-failure` |
| `gateway-fault` | `fault-gateway-connect-hold`, `fault-gateway-connect-release`, `fault-gateway-connect-failure` (`operation`, `error`), `fault-gateway-public-arm-failure`, `fault-gateway-upstream-arm-failure` |

`fault-gateway-connect-release` is the in-timeline clearing form of `fault-gateway-connect-hold` (`SimConnectHold::release`): it closes a hold window mid-scenario, so the scenario can explore a probe released before or after an apply. The `heal` row also releases any hold still open, so a plan whose hold has no release row still ends released. A release row is planned only while a hold is open: the planner never plans a release with no open hold, and a plan carries at most one release per hold. Both ops belong to the `gateway-fault` class; a scenario that declares the class declares both.

`fault-volume-backing-drain` is likewise the in-timeline form of `SimVolumeBacking::drain`, the clearing hook of a held claim (a no-op while a VMM is alive, as in #44): `heal` invokes `drain`, so a plan whose drain row is removed still ends drained. For #46 this is the contract: removing the drain row keeps the verdict green (the successor attaches once `heal` drains the claim) but changes the semantic digest, because the drain row is what places the release inside the timeline (a seeded offset 0..=29 s after the successor's `launch`) rather than at `heal`.

- Workload ops are scenario-chosen kebab names that never start with `fault-` and never equal `heal`. Pinned because tests and the validation decision identify them: the cluster scenario's write op is `write`; the volume scenarios' launch op is `launch`; the volume single-writer attack (the second launch while the first runs) is `attack-concurrent-launch`.
- **Off-spec rows** (a row with no spec action, § "Quint trace validation"): the substring `attack` appears only in an attack op, and `create-failure` only in `fault-vmm-create-failure`. The pure on-spec decision keys on the op name, so no other op may carry either substring.
- The tests identify rows by `starts_with("fault-")` plus a class substring (`partition`, `gossip-loss`, `gossip-reorder`, `wall-clock-step-back`) or by the off-spec substrings; the names above satisfy each and no op outside its class carries another class's substring.

`clock-wall-step-back`: `max_back` is declared per scenario and is smaller than every wall-clock duration the scenario's liveness check depends on (an SVID validity, a retry `max_duration`), so the jump can reorder wall-clock-derived values but not expire what liveness needs. The liveness check runs on the logical clock and must hold after the jump.

### Scenarios, declared classes and spec coverage

**Rule.** A scenario declares every class that can affect its property: (a) its world holds the adapter the class's hooks mutate, or the extension adds it through a port the owner under test already takes; (b) the owner reacts to the fault in a way the property constrains; (c) for a scenario validated against a Quint spec, the fault has an action in the spec's alphabet, otherwise a schedule holding it is not validated (ADR-0401). A scenario that fires no hook of a declared class today is extended in this feature to receive it: its row enum gains the fault ops and its oracle states what the owner promises under the fault, citing the owner contract that promises it (an ADR or trait documentation). An oracle with no promise behind it is not written. Worlds that must gain an adapter: #24 replaces its fixture write-back with `SimDataplane` (which implements `ProgrammedServiceView`); #42 and #43 add `SimGatewayConnectDataplane::fail_next`. #39's world already applies the reclamation plan through `SimVmHostState`; it swallows the apply errors (`let _ =`, `inv/vm_reclamation.rs:99-111`), so the extension makes it observe them rather than adding an adapter. Oracles, fixtures and per-scenario extensions are DISTILL's.

Class drops (ruling 2026-12-09, from DISTILL's per-cell review): a class stays out of a scenario when no owner contract promises an oracle for it or rule (b) fails. Dropped: `driver-exit` from #28 and #29 (GC stamps `Running` rows only; no written promise for rows that crashed before GC); the probe fault from #39 (`inject_probe_fault` is a boot gate no scenario world calls); `clock-wall-step-back` from #28 (the GC arm reads no wall clock) and from #35 (its duration sub-drive uses a 1 ms `max_duration`, which `max_back` cannot stay below); `driver-start-rejection` from #26 (it constrains the property only through delay). #4 keeps its four gossip classes: ADR-0395 is their promise.

| # | Scenario | Declared classes | Validated spec |
|---|---|---|---|
| 4 | `sim-observation-lww-converges` | `gossip-partition`, `gossip-loss`, `gossip-reorder`, `gossip-stall` | none |
| 5 | `replay-equivalence-provision-record` | `journal-fsync-failure`, `observation-write-failure` | none |
| 18 | `write-through-ordering` | `view-store-fsync-failure` | none |
| 24 | `hydrator-eventually-converges` (carries `hydrator-idempotent-steady-state` as a post-convergence check) | `dataplane-update-failure` | none |
| 26 | `exit-event-observable-outcome` | `driver-exit`, `observation-write-failure`, `observation-read-failure`, `clock-wall-step-back` | none |
| 27 | `terminal-contention-converges` | `driver-exit`, `driver-stop-failure`, `clock-wall-step-back` | none |
| 28 | `workload-gc-orphan-converges` | `driver-stop-failure`, `observation-read-failure` | none |
| 29 | `workload-gc-resubmit-creates-fresh` | `driver-stop-failure`, `driver-start-rejection`, `observation-read-failure`, `clock-wall-step-back` | none |
| 30 | `workflow-journal-write-ordering` | `journal-fsync-failure` | none |
| 31 | `workflow-exactly-once-effect-on-resume` | `journal-fsync-failure`, `observation-write-failure` | none |
| 33 | `workflow-budget-exhaustion-mints-terminal` | `journal-fsync-failure`, `observation-write-failure` | none |
| 35 | `workflow-per-step-retry-policy-governs-redrive` | `journal-fsync-failure`, `observation-write-failure` | none |
| 36 | `svid-running-set-holds-valid-svid` | `observation-write-failure`, `observation-read-failure`, `clock-wall-step-back` | none |
| 39 | `vm-reclamation-converges` (carries `supervised-vm-survives-every-tick` as a per-event check and `vm-reclamation-idempotent-steady-state` as a post-convergence check) | `vm-host-fault` | none |
| 42 | `gateway-application-generation-lifecycle-is-safe` | `gateway-fault` | `gateway_application.qnt` |
| 43 | `gateway-application-shutdown-converges` | `gateway-fault` | none |
| 44 | `volume-single-writer` | `vmm-fault`, `volume-backing-fault` | `node_volume.qnt` |
| 45 | `volume-data-survives-restart` | `vmm-fault`, `volume-backing-fault` | `node_volume.qnt` |
| 46 | `volume-no-drain-failure-charges-budget` | `vmm-fault`, `volume-backing-fault` | `node_volume.qnt` |

Specs without a DST scenario, and scenarios without a spec, are tracked in GH #413.

There is no `transport-partition` class: a partitioned `SimTransport` send returns `Ok` and the datagram is dropped silently (`adapters/transport.rs:134-146`), and the only worlds holding a `SimTransport` are workflow scenarios whose owner cannot observe the drop. The `SimTransport::partition` and `repair` hooks stay for their own tests.

### Planner behaviour (pure function of the `faults` and `schedule` streams)

1. n = number of declared classes. If n = 0 the schedule holds workload rows and a `heal` row only.
2. k uniform in 1..=n; the chosen classes are a uniform k-subset drawn without replacement.
3. Per chosen class a weight uniform in 1..=100 (not stored) sets the number of fault rows for the class: non-decreasing in the weight, at least one, at most the scenario's declared cap.
4. Fault rows take offsets uniform in the scenario's bounded fault phase, interleaved with workload rows; parameters are drawn from ranges the scenario declares for the class.
5. One `heal` row follows the last fault-phase row. Executing it clears every fault that remains in the schedule's fault rows (each class's clearing form, in `FaultClass` declaration order), then calls the gossip router's `heal_all` if a gossip class remains.
6. Safety checks run after every row of both phases; liveness only in the heal phase, up to the bound.
7. The planner of a scenario with a spec tracks the spec's own state as a pure function of the rows planned so far and plans a row only when the spec's matching action is enabled and the spec instance's bounds hold. Rows with no spec action (the single-writer attack, `SimVmm::inject_create_failure`) are distinct row `op`s.
8. **Guards at apply time.** A planner cannot predict whether a timing-dependent guard will hold when a row fires (a launch whose predecessor still holds the lane). `apply` re-checks each guard against observed owner state. A row whose guard does not hold is still applied and the scenario's checks still run, but the run's `spec_trace` is `Some(Err(NotValidated))`: the trace leaves validation and is never reported as a Quint rejection. A fresh plan whose trace is not validated is a planner defect (obligation 13d), except a trace over a volume cap (§ "Spec-side contract").
9. **Reclaim.** After a control-plane crash a live VMM is an orphan until the restart's reclamation ends it. The planner plans no launch row while it tracks an orphan; the effect is recorded as `OrphanReclaimed`.
10. **Gossip loss and reorder must act on something.** `lose_pending` and `reorder_pending` act only on deliveries pending at the call, and a delivery is pending only between a write and `at + gossip_delay`. The planner therefore places every `gossip-loss` and `gossip-reorder` row immediately after a write row on the same link at the same `at_ms` (file order: write, then fault), so the fault row fires inside the write's `gossip_delay` window. It tracks, per directed link, the writes planned since the link's last fault row, and draws `messages` (loss) and `window` (reorder) in `1..=pending` for that link; a link with no pending write gets no loss or reorder row (a `window` of 1 is a no-op and is never planned). Chosen loss or reorder rows that cannot be placed under this rule are dropped, and the class counts as unfired for the seed.
11. **`gossip_delay_ms` has a declared range.** The cluster scenario declares `GOSSIP_DELAY_MS` as an inclusive range (a lower bound large enough that two writes planned within one delay window exist, an upper bound below the fault phase length so deliveries land before the `heal` row); the planner draws `draws.gossip_delay_ms` uniformly from it in the `faults` stream. Offsets of workload writes are drawn so that, for a seed with a loss or reorder class chosen, at least one write pair falls on a link within one delay. The values are DISTILL's, reviewed with the scenario.

Liveness bound: each scenario declares its bound, in its own logical tick counted from the `heal` row, with the reason recorded in its documentation (what the owner needs, after heal, to reach the property). The bound is not stored in schedule files and is reviewed in DISTILL.

### Seed-dependent workload rows (the seven timeline scenarios)

A scenario whose events do not depend on its seed is insensitive (§ "Trace digests", sensitivity). The scenarios #24, #26, #27, #28, #29, #36 and #39 carry the contract below; a trace whose per-phase event is one constant pass/fail label, or one `run` row per fixed phase with a single `u64` draw, does not meet it.

**Rules (all seven).**

1. **Rows carry the draws.** The planner draws every workload-row field in `Harness::plan` and writes it into the row: counts, categories, orderings, offsets and numeric parameters from the `workload` stream; identifier text (workload, allocation, service ids) from the `ids` stream. Execution draws nothing; a replayed file re-runs the same rows. The row set is the scenario's closed row type (§ "Schedule file"); a scenario's old fixed fixture (the three-alloc churn, the three service shapes) is one point of its draw space, not the whole of it.
2. **Production-reachable inputs only.** Identifiers satisfy their newtype grammar. No two services name the same endpoint; mesh backends are workload addresses carved from `WORKLOAD_SUBNET_BASE`, remote backends are outside it. A state only a test override produces is not drawn (`development.md` § "Ground the premise").
3. **What the trace records.** Per workload row, at least one scenario event whose detail carries the row's drawn identifiers and the observed outcome, from the owner's status (the rows it writes, the actions it emits) and the owner's driven-port effects (the dataplane update and its result, the driver stop, the host kill-scope). Collections render in key order. The scenario's pass or fail is the verdict, never a trace event; the driver's row and tick events are `origin = driver` and stay out of the semantic digest. The final-state event renders the world's end state from owner-observed values.
4. **Draw space.** Each scenario's draw space has more than 32 distinct semantic traces; the scenario's own unit test over 64 seeds sees at least two distinct semantic digests (the sweep gate is the standing check).
5. **Ticking** follows § "Timeline semantics" rule 6.

| # | Workload rows (op, drawn fields) | What the seed varies | Owner effects the trace records |
|---|---|---|---|
| 24 `hydrator-eventually-converges` | `service`: `service_id`, `vip`, `shape` ∈ {`remote-only`, `all-mesh`, `mixed-mesh-remote`}, remote and mesh backend lists (`remote-only`: 1..=3 remote; `all-mesh`: 1..=3 mesh; `mixed`: 1..=3 of each) | 1..=4 services, each's shape, backend counts and addresses (distinct across services), the offset at which each joins `desired` relative to the owner ticks | per owner tick, each `DataplaneUpdateService` the hydrator emits and the `SimDataplane` result (`service`, `vip`, sorted programmed backends or `purge`, `ok`/`err`); `converged service=<id> tick=<n>`; the quiescent steady state after the last service converges. Final state: programmed backend set per service, in id order |
| 39 `vm-reclamation-converges` | `vm-alloc`: `alloc_id`, `workload_id`, `category` ∈ {`terminal`, `unknown`, `live-unsupervised`, `supervised`}, `pids` (supervised only, 1..=3 distinct) | 1..=6 allocations, at least one not `supervised`; the category mix; ids; offsets over a fault phase of at least three sweep intervals, so some rows land after a sweep and need a later one | per sweep: `sweep n=<ordinal> actions=<k>`; per action: `reclaim alloc=<id>` or `discard-artifacts alloc=<id>` with the observed `kill-scope`/`discard-artifacts` results (`ok`/`err`; errors are observed, not swallowed). Final state: per allocation, scope present and run dir present, in id order |
| 36 `svid-running-set-holds-valid-svid` | `alloc-state`: `alloc_id`, `workload_id`, `state` ∈ {`running`, `terminated`} | 2..=5 allocations over 1..=3 workloads; each reaches `running` and may later reach `terminated`; ordering and offsets of the transitions | per owner tick: `issue-svid alloc=<id> spiffe=<id> serial=<n>` and `drop-svid alloc=<id>` as the executors act, `audit alloc=<id>` rows written; `held set=<ids>`. Final state: held SVIDs by allocation (spiffe id, serial) and the running set |
| 27 `terminal-contention-converges` | `stop-race`: `workload_id`, `alloc_id`, `base_counter` in 16..=1039, `emit_delay_ns` in 1..=31 | the ids, the LWW counter the Running occurrence starts from, and the driver's exit delay inside the stop race. The race is the property and its verdict sequence is fixed by it; the seed varies the values the owner decides over | per proposal at the observation port: `proposal n=<k> accepted|rejected counter=<c>`; the accepted terminal claim (operator or driver) and its occurrence; route removal and supervision release. Final state: the alloc's current row (state, terminal claim, counter) |
| 26 `exit-event-observable-outcome` | `workload-exit`: `workload_id`, `alloc_id`, `exit` ∈ {`clean`, `crashed` (code 1..=255), `signalled` (signal 1..=31)}, `delay_ms` in 1..=500 after `Running` | 1..=3 workloads, each's exit kind, code or signal and delay. The degraded escalation path is reached by the scenario's `observation-write-failure` fault rows, not by a second fixed phase | per workload: the `alloc_status` rows the exit observer writes (`state`, `terminal`, `restart_count`, last-terminated exit) and the lifecycle event it broadcasts. Final state: alloc rows by id |
| 28 `workload-gc-orphan-converges` | `submit`: `workload_id`; `orphan`: `workload_id` (deletes its intent) | 1..=3 workloads; each submit offset; each orphan offset, at least a declared Running bound after its submit, so orphaning interleaves with other workloads' ticks | per workload: alloc row transitions (`state`, `terminal`); `gc-stop alloc=<id> by=system-gc`; whether a fresh alloc appeared. Final state: alloc rows per workload, in id order |
| 29 `workload-gc-resubmit-creates-fresh` | as #28, plus `resubmit`: `workload_id` after its orphan | as #28, plus the resubmit offset relative to the GC stop and to other workloads' ticks | as #28, plus `fresh alloc=<new> original=<old>` for each resubmitted workload and the original row's preserved `system-gc` claim. Final state: original and fresh alloc rows per workload |

Fault rows (§ "Scenarios, declared classes and spec coverage") interleave with these rows and are recorded by the same events: a fault changes the observed result, never the row.

Ids a scenario supplies follow `ids_seed`; values a production owner mints (an allocation id from the allocator, a `SimCa` serial) follow `entropy_seed`, so the serials in #36 follow the seed. Row structure inside each scenario (a trait, an enum, a generic phase type) is the crafter's.

### Seed-dependent workload rows (the remaining scenarios)

Rules 1 to 5 above and § "Timeline semantics" rule 6 extend to every scenario of `Invariant::ALL` still on the legacy path: #5, #18, #30, #31, #33, #35 (roadmap 01-07) and #42 to #46 (01-08). #4 (01-05) already meets them: its `write` row carries `writer`, `counter` and `state`, offsets come from the `schedule` stream, `gossip_delay_ms` from `faults`, and its one alloc id derives from `ids_seed`.

Additions for these scenarios:

- **Ids.** A scenario holding one identity (a workload, an allocation) derives it from `ids_seed` in world build, as #4 does. A scenario holding several independently drawn identities (workflow instances, route ids) carries each in its rows (rule 1).
- **No timers, no join, no polling.** A scenario holds no tokio timer, `timeout`, `join_all` or `sleep`-poll loop (a scenario with real sockets may poll the socket's observable state a bounded number of times after a settle, rule 5 socket condition 5). Each wait in the legacy source (`poll_until`, `wait_status`, `wait_gates_parked`, `drive_*_to_terminal`, `delivered_count`, `drain_terminal`, `complete_ready`, `settle`'s fingerprint loop, the spawned clock tickers) becomes a heal-phase liveness check or a row offset. Ports are read non-blockingly after the driver's settle (a single poll of the inbox, the emit receiver, a status read); the settle already guarantees in-process deliveries have landed.
- **Defining fault ops are rows from the first conversion.** A scenario whose property is a reaction to one fault converts with that fault as a row op of the pinned `fault-` vocabulary (§ "Row `op` names"), because the legacy source already fires it and a conversion without it drops the scenario's coverage (done in roadmap step 01-07): #18 `fault-view-store-fsync-failure`; #30 `fault-journal-fsync-failure`; #42, #43 `fault-gateway-connect-hold` and `fault-gateway-connect-release` (the pair the legacy cases deliver at fixed slots); #44 to #46 `fault-vmm-kill`, `fault-volume-backing-drain`, `-node-reboot`, `-pause-ensure-after-create`, `-resume-ensure`, `-fail-next-command`. The later class steps (03-03, 03-04, 04-08) add the class declaration, planner placement, the remaining ops and the clearing form in `heal`; they never rename the op.
- **Pinned workload op names** (persisted; none starts with `fault-`, none contains `attack` or `create-failure`, none is `heal`): `view-write` (#18); `start-workflow`, `write-signal`, `restart-engine` (#5, #30, #31, #33, #35; `restart-engine` is the op ADR-0403's oracle section already pins, pulled forward to #5 and #31: their crash is a seeded `restart-engine` row through the production path, not a hand-built raw `ctx`); `apply-route`, `withdraw-route`, `retain-connection`, `restart-owner`, `begin-shutdown` (#42, #43); `launch`, `attack-concurrent-launch`, `restart-control-plane` (#44 to #46). A volume `launch` the planner places while an earlier launch of the workload is pending or its VMM is alive is planned as `attack-concurrent-launch`; the two apply identically and differ only in spec-trace eligibility (§ "Planner behaviour" rule 8).
- **Every plan ends with the scenario's `heal` row**; a scenario with no declared class yet still plans it (the cluster scenario's shape).

#### Workflow and view-store scenarios (roadmap 01-07)

World, common to #5, #30, #31, #33, #35: one `WorkflowEngine::new(SimJournalStore, SimClock, SimTransport, SimEntropy::new(entropy_seed), registry, SimObservationStore::single_peer)` per execution; the registry holds the reference workflows (`ProvisionRecord`, `ProvisionRecordWithSleep`, `ProvisionRecordWithSignalEmit` and the two scenario-local always-transient fixtures). All stores are in-memory sims and none depends on redb semantics: the redb journal's recovery is obligation R-1's, and #18's `SimViewStore` models the port contract the redb view store honours (its own `redb_view_store.rs` tests cover redb). Instances share the engine and journal store; each has its own transport target port, so effect counts attribute to an instance. `start-workflow` is `WorkflowEngine::start` followed by the driver's settle; parked work (sleep, signal poll, retry backoff) wakes on driver advances only. The landing mode is the ruling's: `SimJournalStore::new()` for #5, #30, #31 (landing off, no `[draws]` key) and `SimJournalStore::with_landing(journal_landing_seed)` for #33 and #35, the seed drawn from `faults`.

| # | Workload rows (op: drawn fields) | What the seed varies | Owner and driven-port effects the trace records |
|---|---|---|---|
| 5 `replay-equivalence-provision-record` | `start-workflow`: `instance_id` (`ids`), `shape` ∈ {`provision`, `provision-sleep`, `provision-signal`}, `pre_port` (and `post_port` for sleep), `sleep_s` in 1..=120 (sleep shape), `signal_value` from a closed set of four tokens (signal shape); `write-signal`: `instance_id`; `restart-engine`; declared fault ops (`fault-journal-fsync-failure`, `fault-observation-write-failure`) when 04-08 lands | One instance of each shape on every plan (the legacy coverage K4 relies on) plus 0..=2 extra instances of a drawn shape; every instance's ports, sleep length and signal value; 0..=2 `restart-engine` rows placed before a start, inside a sleep window, while blocked on the absent signal, between a `write-signal` and the terminal, or after the terminal; the `write-signal` offset relative to a restart | per instance: `start`, then `journal instance=<id> idx=<n> kind=<Started\|RunResult\|SleepArmed\|SignalAwaited\|SignalSeen\|ActionEmitted\|Terminal>` for each entry appended since the last row, `effect instance=<id> port=<p> bytes=<n>` per datagram delivered, `emit instance=<id>` per action on the emit channel, `terminal-row instance=<id> status=<completed\|failed:<kind>>`, `engine-restarted`. Final state: per instance, the journal kind sequence and the terminal status. Oracle: the journal kind sequence, recorded step contents and terminal equal those of a fault-free, restart-free execution of the same rows; no recorded step re-fires after a restart; one `Terminal` entry; terminal row within the liveness bound after `heal` (the bound covers the longest drawn `sleep_s`) |
| 18 `write-through-ordering` | `view-write`: `target` (`workload/<id>`, id from `ids`), `counts` (1..=3 `alloc_id` to a count in 1..=50); `fault-view-store-fsync-failure`; `heal` | 1..=3 targets, 3..=10 writes, which writes fall under the armed fault (1..=2 arm windows, each closed by `heal` or a second window before it), the counts and ids | per `view-write`: `write target=<t> ok\|err`; after every row a `bulk_load` read: `loaded target=<t> counts={<alloc>:<n>,..}` in key order. Final state: every target's loaded view. Oracle: after a failed write the loaded view equals the last successful write for that target (nothing partial); the first heal tick re-applies the last write that failed, which succeeds and is then the loaded view |
| 30 `workflow-journal-write-ordering` | `start-workflow` (`shape` ∈ {`provision`, `provision-sleep`}); `fault-journal-fsync-failure`; `heal` | the shape; the fault offset relative to the instance's phase (before start so step 0's append fails, inside the sleep window so the post-sleep step's append fails, after the terminal so nothing is affected); the heal offset; 1..=2 instances so a second instance's journal is checked unaffected (DST-3) | `start`, `fault: journal fsync armed\|cleared`, `journal instance=<id> idx=<n> kind=<k>` per entry, `effect` per datagram, `terminal-row`. Final state: per instance, journal kinds and terminal. Oracle: no phantom entry while armed; no entry appended past the failing step; the effect of a step fires once per step; the instance completes after heal (the ADR-0404 form). Until step 04-02 lands the in-place retry, the scenario drives a raw `ctx` with an interim `ctx-run` row (the step) in place of `start-workflow`, same fault and heal rows; 04-02 replaces it with the engine form |
| 31 `workflow-exactly-once-effect-on-resume` | `start-workflow` (`shape` ∈ {`provision-sleep`, `provision-signal`}, params as #5); `write-signal`; `restart-engine`, at least one placed after the instance's first recorded step | the shapes, ports, sleep length; the restart offset inside the parked window (a restart is drawn strictly between the first recorded step and the wait's end); 1..=3 instances; 1..=2 restarts; whether the signal arrives before the restart | as #5. Oracle: a step recorded before a restart delivers no further datagram after it; the run reaches the terminal a restart-free execution reaches |
| 33 `workflow-budget-exhaustion-mints-terminal` | `start-workflow` (`always-transient` fixture): `instance_id`; `restart-engine` (04-08); declared fault ops (04-08); `heal`; `[draws].journal_landing_seed` | 1..=3 instances, their ids and start offsets, so the instances' retry and terminal events interleave differently per seed; restarts and faults once 04-08 lands | per instance: `drive instance=<id> n=<k>` (the body's drive count), `retry-attempted instance=<id> n=<k>` per `RetryAttempted` entry, `terminal-row instance=<id> status=failed:<kind>`; with faults, `journal-landed instance=<id> kind=Terminal yes\|no`. Final state: per instance drives, retries, terminal kind |
| 35 `workflow-per-step-retry-policy-governs-redrive` | `start-workflow` (`per-step-policy` fixture): `instance_id`, `gate` ∈ {`attempts`, `duration`}, `max_attempts` (`attempts` gate: 1..=5, never `WORKFLOW_RETRY_BUDGET`; `duration` gate: 50..=100), `max_duration_ms` (`duration` gate: drawn below the cumulative backoff of the instance's first drawn `max_attempts` re-drives; range declared by the scenario from the engine's published backoff constants, DISTILL's); `restart-engine`, fault ops (04-08); `[draws].journal_landing_seed` | One instance of each gate on every plan plus 0..=2 extras; the drawn attempt count and duration window, so the number of re-drives before the engine mints `BudgetExhausted` differs per seed | as #33, plus the gate: `drive`, `retry-attempted`, `terminal-row status=failed:budget-exhausted`. Oracle: `attempts` gate re-drives exactly `max_attempts` times; `duration` gate records strictly fewer `RetryAttempted` than `max_attempts` |

Draw space (rule 4): each scenario above has more than 32 distinct semantic traces (ids, shapes, counts and restart placement for #5 and #31; instance interleaving and the drawn policy for #33 and #35). For #18 and #30 the behaviour-level variation is where the fault falls against the write or the instance's phase; ids alone would not satisfy rule 4 for them, so their planners draw the fault offset over every phase named in the row.

#### Gateway scenarios (roadmap 01-08)

World: the production `GatewayApplicationOwner` composed as `compose` does today over `LocalIntentStore::open_in_memory()`, `SimObservationStore::single_peer`, `SimDataplane`, `SimClock`, `SimCa`, `SimKek`, `SimGatewayRelay`, `SimGatewayConnectDataplane` with its `SimConnectHold`, `SimGatewayClientMtls` and `SimGatewayIdentityLifecycleControl`. These are the existing sim adapters (`adapters/gateway.rs`); the relay already runs scripted legs on the injected clock. `begin-shutdown` and the shutdown half of `restart-owner` call `GatewayHandle::shutdown(grace)` and keep its future (spawned, because it waits on the injected clock while later rows apply; this is an owner invocation, not a ticker); the world reads `is_finished` after each settle, and a restart composes the successor when it sees the shutdown finished (the world's response to a driver advance; no loop in `apply`).

| # | Workload rows (op: drawn fields) | What the seed varies | Owner and driven-port effects the trace records |
|---|---|---|---|
| 42 `gateway-application-generation-lifecycle-is-safe` | `apply-route`: `route_id` (one id per plan, `ids`), `hostname` (`ids`, `PublicHostname` grammar), `path` (1..=3 segments, `ids`), `path_match` fixed `segment_prefix`; `withdraw-route`; `retain-connection`: `retain_span_ms` in 500..=5000 (the script's keep-alive idle span before the peer's `close_notify`; the close is time-driven, so there is no release row); `restart-owner`; `fault-gateway-connect-hold` and `-release`; a trailing `begin-shutdown` (`grace_ms` in 1000..=30000) in every plan, see "Closing shutdown of #42" below | 2..=3 applies of the Route (`LIFECYCLE_APPLIES`); where each hold window opens (only with no gate in flight) and closes relative to applies; whether a retained connection exists on the Current at an apply, a withdraw or a restart, and its span relative to those offsets (the legacy three fixed tails become offset orderings); up to 2 restarts drawn, each kept only while stages stay within the spec's generation bound (each restart re-stages the live Route under a new gid, so applies + restarts ≤ `MAXG` = 4; three applies allow at most one restart) | per row: `<op> listener=<bound\|unbound> staged=<g> current=<g> draining=[<g>,..] unavailable=<reason\|-> connect=<state> intents=<n> receipts=<n>` with generations by first-appearance ordinal; `fault: connect probe held\|released`; `connection retained\|closed`. Final state: the status row and live connect counts. Oracle: Staged never equals Current; a generation superseded while its probe was held never becomes Current or reappears; a displaced generation drains while a retained connection is open; restart relists durable intent without resurrecting a withdrawn or superseded generation. The legacy per-apply-ordinal expectations become predicates over the generation ledger the world builds from the status reads, since the apply count and hold placement vary |
| 43 `gateway-application-shutdown-converges` | `apply-route` (1..=3), `retain-connection` (`retain_span_ms` as above), the hold and release faults, `begin-shutdown`: `grace_ms` in 1000..=30000 (legacy 5000) | the order and offsets of probe release, connection close (span) and shutdown begin (the legacy six permutations become offsets); the grace against the span, so a connection may outlive the grace | as #42, plus while shutdown is in progress a label-only event (a status read then depends on shutdown progress), then `report clean=<b> forced=<n> identity_empty=<b> residual=<..>` when it finishes. Oracle: after shutdown the listener is unbound, nothing Staged or Current remains, leases are joined, identity and ledger are empty, the dataplane holds no intent or receipt |

**Closing shutdown of #42 (ruling 2026-12-18).** The legacy #42 evaluator ended every case with `handle.shutdown(SHUTDOWN_GRACE)` and failed on `!finished.is_clean()` (forced connections, task failures, cleanup failures, application errors, identity slot, residual connect state). The timeline keeps that oracle: every #42 plan carries exactly one `begin-shutdown` row as its last workload row, before `heal`, and the scenario applies the same closing-report oracle as #43 (`report clean=true forced=0 identity_empty=true residual=none`, listener unbound, nothing Staged or Current, leases joined, dataplane holds no intent or receipt). Placement keeps the report clean by construction: the row's offset is after the last other workload row and after every drawn `retain_span_ms` has elapsed (so no connection is forced), and any hold window still open is closed by a planned `fault-gateway-connect-release` before it. A multi-generation lifecycle therefore asserts no leak at the end. A shutdown that finishes unclean is a scenario failure whose trace names the report fields; #42 draws no cleanup fault, so `is_clean()` false is always a defect. `begin-shutdown` is in #42's row enum (it is in the union of #42's ops) and in #43's.

**Row enums are per scenario (restated).** Each scenario's row enum is exactly its own op union (§ "Schedule file"): #42 and #43 each get their own gateway row enum, never one shared `GatewayRow` (an op outside a scenario's union is a parse error for that scenario, including `begin-shutdown`'s `grace_ms` field and #43's ops absent from #42), and #44, #45 and #46 each get their own volume row enum, never one shared `VolumeRow`. Shared helpers apply rows to the world; the enums, their planners and their parse tables are not shared.

**Stores and real I/O.** The intent store is in-memory (table above); the observation store, dataplane, CA, KEK, relay and connect dataplane are the existing sims. Three things have no sim replacement in `adapters/` and stay real, with no new port in `overdrive-gateway`: the owner binds a real listener (`overdrive-gateway/src/application.rs:908`) and the scenario connects to it with a real `TcpStream`; the connector issues a real loopback `connect(2)` to the Service frontend (`connector.rs:93`), so the world holds a real listener at the frontend address; the owner reads the certified-key files by path and refuses a key readable by group or other (`certified_key.rs:763`), so the world writes them with mode 0600 into a `TempDir`.
- **Sockets.** The five socket conditions of § "Timeline semantics" rule 5 are the contract. Every production deadline in the gateway is a `Clock` port sleep (`connector.rs:94`, `application.rs:514` and others) and `SimClock` timers fire only on `SimClock::tick`, so no tokio deadline races these sockets; the scenario's own peers (the client `TcpStream`, the frontend listener's accept task) run inside the runtime; a scenario observation after a row waits for the I/O-woken task (two settles per hop, or a bounded poll). No address, port or path reaches a trace event or a traced error (rule 5 (d)).
- **Files.** The certified-key files are constants written with mode 0600 into a `TempDir`; the file conditions of rule 5 apply (no path in a trace or error).

#### Volume scenarios (roadmap 01-08)

World: `VmDriver::start` over a recording `Vmm` double on `SimVmm`, `SimVolumeBacking` (through `SimVolumePoolProbe::composed(..).probe()`), a stepped `SimBeaconIo`, `SimClock`, `SimCgroupFs`, `SimCgroupAccounting`, `SimVmHostState`, `SimObservationStore::single_peer`, `SimGuestStreamDial` and the sim probers: all existing adapters. A `launch` row spawns the workload's `VmDriver::start` behind the per-workload launch lane (the production shape: the action shim runs `start` on its own task and one convergence lane runs a workload's launches one at a time); the handle is held by the world, and `restart-control-plane` aborts every pending handle and rebuilds the driver (the process died, so the abort models the death and is not a shutdown mechanism). The guest's READY is the world's deterministic response to a VMM appearing (queue, accept, read: the three releases the legacy `play_ready` makes), not a row; it is recorded as `GuestReady`. The dedicated `isolated` OS thread is removed; the launch path's blocking work runs on the timeline runtime's one blocking-pool thread (§ "Timeline semantics" rule 5, file conditions). The trace uses the `VolumeEffect` vocabulary of § "Vocabularies and bindings" as event labels, with allocation ordinals and never a pid, path or CID: `launch-begun`, `ensure-created`, `ensure-activated`, `claim-observed claim=<free\|held-live\|held-dead>`, `vmm-create-accepted\|refused`, `guest-ready`, `start-returned outcome=<ok\|held-volume\|volume-unavailable\|command-failed\|boot-deadline-exceeded>`, `vmm-killed`, `claim-drained`, `node-rebooted`, `control-plane-restarted`. The world's `SPEC` binds `VolumeEffect` to `node_volume.qnt` (§ "Quint trace validation").

| # | Workload rows (op: drawn fields) | What the seed varies | Oracle (owner effects as above) |
|---|---|---|---|
| 44 `volume-single-writer` | `launch`, `attack-concurrent-launch`, `restart-control-plane`; `fault-vmm-kill` (`slot`: index among live VMMs, a no-op with none), `fault-volume-backing-drain` (a no-op while a VMM is alive, as legacy), `fault-volume-backing-node-reboot` (the world also restarts the control plane, as legacy), `fault-volume-backing-pause-ensure-after-create` with its `fault-volume-backing-resume-ensure`, `fault-volume-backing-fail-next-command`; workload id and launch tokens from `ids_seed` | 4..=12 rows (legacy); the op mix at the legacy weights; the gap between rows 1..=40 s (the legacy `Pass`), as row offsets | at most one VMM alive at any row; no `vmm-create-accepted` while the claim is held; every launch declares and attaches the volume |
| 45 `volume-data-survives-restart` | the row set of #44 under its own planner stream | as #44, its own draw | one volume created for the workload; every launch attaches the same device |
| 46 `volume-no-drain-failure-charges-budget` | `launch` (first), `fault-vmm-kill`, `launch` (successor), `fault-volume-backing-drain` | the kill's offset after the first launch's READY; the successor's offset 0..=5 s after the kill; the drain's offset `d` in 0..=29 s after the successor's `launch` (the legacy drain delay) | the successor's `start` does not return before the drain, no second VMM is created while the claim is held, and after the drain the successor attaches within the bound (30 s, DISTILL §9) |

**Store.** In-memory sims throughout; there is no intent store and no redb. The owner's launch path does file work under `VmHostLayout` paths (`vm_driver.rs:348-425, 1341, 1531, 1603, 1800`, `tokio::fs`) that no sim adapter replaces; the world gives it a `TempDir` holding the two staged inputs (rootfs and a kernel header). These real files stay: the file conditions of § "Timeline semantics" rule 5 are the contract. One blocking-pool thread on the timeline runtime fixes the completion order of the file work; no path, pid or CID reaches a trace event or a traced error; the world uses `SimVmHostState`, so no real directory listing exists in this world (a world that used the real `VmHostState` would sort its `read_dir` results before they could reach the trace). Determinism also rests on the lane (one launch's file chain is in flight at a time) and on the settle covering `spawn_blocking`; the control-plane restart settles before the successor driver is built, so an aborted launch's blocking job completes first. Residual: disk errors (EIO, ENOSPC) on these paths are not seed-explorable; a disk-fault class would be a separate proposal.

#### Sequencing against the roadmap and #18's owner

- **Fault ops from the first conversion.** Each scenario's defining fault op is a row of its first converted row type (step 01-07 for #18 and #30; 01-08 for #42 to #46); the roadmap notes carry that wording. #5 and #31 build their crash through a seeded `restart-engine` row on the production path, not a hand-built raw `ctx`. The plain `provision` shape has no mid-body crash point without a journal fault; it is exercised uninterrupted and across a restart before the start or after the terminal.
- **#30.** Its legacy oracle is the pre-ADR-0404 contract and drives a raw `ctx`; the engine form pinned above fails until step 04-02 lands the retry in place. #30 therefore converts on a raw `ctx` with an interim `ctx-run` row (the step) in place of `start-workflow`, same fault and heal rows; 04-02 replaces it with the engine form.
- **#18.** It is owned at the `ViewStore` port: the evaluator exercises the port, and DISTILL's per-class cell and roadmap 03-03 pin the port-level oracle. The runtime-level ordering has its own integration test (`reconciler_runtime_view_store.rs::runtime_writes_through_before_in_memory_update`).

- **Stale text found while reading (D12, no decision).** `invariants/mod.rs` `WriteThroughOrdering` doc (runtime claim, above); `volume_launch.rs:25-27` ("NOT in `Invariant::ALL`", false; already in the roadmap's 01-08 notes); `gateway_application.rs` module doc (the digest packed into `cause`, ends with 01-08).

## `[REF]` Sim fault hooks (ADR-0395)

New async methods on `SimObservationCluster` (same panic-on-unknown-`NodeId` convention as `partition`/`repair`). None draws randomness. Each acts on the deliveries pending at the call; nothing is armed for later.

```rust
impl SimObservationCluster {
    /// Withhold up to `messages` of the deliveries pending on the directed link `from -> to`, oldest first.
    /// Withheld deliveries are never delivered by `advance`. Fewer pending: all of them are withheld.
    pub async fn lose_pending(&self, from: &NodeId, to: &NodeId, messages: NonZeroU32);
    /// Up to `window` of the deliveries pending on `from -> to` become deliverable in reverse enqueue order.
    pub async fn reorder_pending(&self, from: &NodeId, to: &NodeId, window: NonZeroU32);
    /// While stalled, `node` applies no incoming and emits no outgoing delivery; traffic stays queued in order.
    /// Writes the node accepts locally are kept.
    pub async fn stall(&self, node: &NodeId);
    pub async fn unstall(&self, node: &NodeId);
    /// Repair every partition, unstall every node, and re-offer every delivery loss withheld, in original
    /// order, with `deliver_at = now + gossip_delay`.
    pub async fn heal_all(&self);
}
```

Observable invariants: after `heal_all` and a drain, every peer's rows equal the last-write-wins merge of all rows ever written (`check_lww_convergence`); with none of the new hooks used, behaviour is byte-identical to today's; loss is withheld until heal and never permanent (it does not model Corrosion's sync); `reorder_pending` with window 1 is a no-op; a hook with nothing pending is a no-op; `stall` of a node with no queued traffic changes nothing observable until traffic arrives.

`SimClock::step_wall_clock_back(by)` keeps its contract: a one-off jump with no undo.

## `[REF]` Schedule file (ADR-0398; persisted)

TOML. Seeds and draws that are `u64` are **decimal strings** (a `u64` above `i64::MAX` is not a TOML integer).

```toml
invariant = "volume-single-writer"     # canonical kebab name; selects the row type; unknown name is a parse error
seed = "17283645"                      # the per-seed RootSeed that produced it; informational on replay
git_sha = "22d9a8f52"                  # informational

[draws]                                # every run-time draw; replay uses nothing else
entropy_seed = "9120934871"
ids_seed = "552"
runtime_rng_seed = "7781"
gossip_delay_ms = 10                   # present only for scenarios with a cluster
journal_landing_seed = "3318"          # present only for the scenarios whose oracle checks landing (#33, #35); drawn from `faults`

[[row]]
at_ms = 0
op = "launch"                          # workload op: closed kebab name chosen by the scenario

[[row]]
at_ms = 40000
op = "fault-volume-backing-drain"      # fault ops are prefixed `fault-`; fields are that op's hook arguments

[[row]]
at_ms = 90000
op = "heal"
```

- The reader parses the file as a TOML table, reads `invariant`, and deserializes the whole table into that scenario's file type. There is no type-erased row placeholder and no `flatten`.
- `row` is an array of tables, each an internally tagged enum on `op`; each variant is a struct carrying its own `at_ms` and fields, with `deny_unknown_fields`. The row enum is the union of the scenario's workload ops, its declared fault ops and `heal`.
- An unknown `op`, an unknown or missing key in `[draws]` or a row, a non-decimal seed, an unknown invariant, or a variant that no longer exists is a parse error. There is no lenient mode.
- `at_ms` is whole milliseconds; rows are written sorted by `(at_ms, original order)`.
- The file carries no schema version, fault weight or cause. A change to a row enum rewrites the affected corpus files in the same commit.

```rust
pub struct ScheduleFile { /* invariant, seed, git_sha, draws, rows */ }
impl ScheduleFile {
    pub fn read(path: &Path) -> Result<Self, ScheduleFileError>;
    pub fn write(&self, path: &Path) -> Result<(), ScheduleFileError>;
    /// The scenario the schedule names, read from the parsed body.
    pub const fn invariant(&self) -> Invariant;
}
/// Distinguishes an I/O failure from a parse failure; each carries the path, and `Display` names it.
pub enum ScheduleFileError {
    Io { path: PathBuf, source: std::io::Error },
    Parse { path: PathBuf, detail: String },
}
```

`invariant` exists so the `dst` binary reads a `--replay` file exactly once, with `ScheduleFile::read`. A read or parse error is the replay's `schedule-file` failure (exit 1, no quint probe, because no validated scenario is involved). For a parsed schedule, the quint probe (§ "`quint` missing or unfit") takes the replay's bindings from `spec_coverage(schedule.invariant())`. The file is not read a second time anywhere (Decision 10, approved 2026-12-27).

### Public paths at the `overdrive_sim` crate root

Re-exported from the crate root (ruling 2026-12-09), so a test or the `dst` binary names each as `overdrive_sim::<Name>`: `RootSeed` (`FromStr::Err` is `std::num::ParseIntError`), `ScheduleFile`, `ScheduleFileError`, `TraceDigest`, `TraceDigestParseError`, `Sensitivity`, `sensitivity`, `SENSITIVITY_MIN_SEEDS`, `TwinnedReport`, `TwinMismatch` (§ "Twin comparison surface"), `FaultClass`, and the spec surface of § "Quint trace validation": `spec_coverage`, `SpecCoverage`, `SpecBinding`, `SpecRun`, `SpecStep`, `NotValidated`, `VolumeEffect`, `ClaimRead`, `LaunchClaim`, `StartOutcome`, `GatewayEffect`, `ApplicationStatusRead`; the rest of the module is `overdrive_sim::spec`. The existing re-exports (`Harness`, `Invariant`, `InvariantResult`, `InvariantStatus`, `RunReport`, `Failure`) stay.

## `[REF]` Trace digests and the two sweep checks (ADR-0396)

```rust
pub struct TraceDigest([u8; 32]);     // Display / FromStr: 64 lowercase hex chars

pub struct InvariantResult {
    pub name: String, pub status: InvariantStatus, pub tick: u64, pub host: String, pub cause: Option<String>,
    pub trace_digest: TraceDigest,       // full digest
    pub semantic_digest: TraceDigest,    // scenario events + final-state event only
    pub spec_trace: Option<Result<SpecRun, NotValidated>>,   // § Quint trace validation
}
pub struct Failure { pub invariant: String, pub tick: u64, pub host: String, pub cause: String }
pub struct RunReport { pub seed: RootSeed, pub invariants: Vec<InvariantResult>, pub wall_clock: Duration, pub failures: Vec<Failure> }
```

- **What a trace records.** Both digests record owner status and owner and driven-port effects only. They never record timer registration, arm poll order or any other scheduler-internal event. The traces are therefore twin-identical even on an unseeded runtime (V-8, measured on stable tokio: 0/100 mismatches on that trace; the strict trace that also logs `SimClock` sleep begin/drop order differed in 85 to 94/100, which is why it is not recorded). The runtime's `rng_seed` additionally fixes the poll order of unbiased `select!` arms; the settle does not substitute for it, and it does not substitute for the settle.
- Each event is a logical time, one label and a detail string. The detail is a deterministic function of scenario state: never a process id, path, OS-assigned port, wall-clock time, `Instant` or map-iteration-order text; ordered collections only. Events come from one scenario-global sink in global order across instances.
- **Full digest** = SHA-256 over every event, driver row-boundary events included: `at_ns_le8 ‖ len_le4 ‖ label ‖ len_le4 ‖ detail`.
- **Semantic digest** = SHA-256 over the scenario-emitted events only (no times, no driver events), in order, ending with the **final-state event**: the scenario's final world state rendered with ordered collections. Every scenario must emit it: a scenario that emits nothing makes the twin check vacuous (two empty traces always match).
- **Twin check:** plan and run a seed twice on independent runtimes and compare full digests. A mismatch prints the first diverging event (index and both events) and is failure kind `twin-mismatch`. No trace files are written.

### Twin comparison surface

The twin comparison lives in the library, in `Harness`, because only the library holds the event lists; `InvariantResult` stays digests only and no run retains its events.

```rust
impl Harness {
    /// `run`, plus the twin check: each selected scenario is planned once (planning is pure) and
    /// executed twice, one after the other, each on its own paused runtime built from the plan's
    /// `runtime_rng_seed`. `report` is the first execution's. A scenario whose two full digests differ
    /// yields one `TwinMismatch`, in catalogue order.
    pub fn run_twinned(self, seed: RootSeed) -> Result<TwinnedReport, HarnessError>;
}

pub struct TwinnedReport { pub report: RunReport, pub mismatches: Vec<TwinMismatch> }

/// The first place two executions of one plan differ. Both sides are the events rendered as
/// `t=<at_ns>ns <scenario|driver> <label>: <detail>`; a side is `None` when that trace ended first.
pub struct TwinMismatch { pub invariant: String, pub index: usize, pub first: Option<String>, pub second: Option<String> }
impl fmt::Display for TwinMismatch { /* `<invariant>: event <index>: first=<text|none> second=<text|none>` */ }
```

The `dst` binary calls `run` for a seed with no twin check (`--twin-every`), `run_twinned` for a twinned seed, and never twins a `--replay`. It prints each `TwinMismatch` through `Display` and records kind `twin-mismatch` in `summary.json`. `index` is the 0-based position in the full event list (driver events included), the first position where the executions differ. A mismatch exists iff the full digests differ; `first_divergence` over the two event lists locates it.

### Public set of the trace module

`mod trace` is crate-private. The crate root re-exports exactly: `TraceDigest`, `TraceDigestParseError` (`TraceDigest`'s `FromStr::Err`), `Sensitivity`, `sensitivity`, `SENSITIVITY_MIN_SEEDS`, and (from `harness`) `TwinnedReport`, `TwinMismatch`. `Sensitivity` and `sensitivity` are public because the sweep aggregation runs in the `dst` binary: it collects `InvariantResult::semantic_digest` of the fresh seeds per scenario (corpus replays excluded) and calls `sensitivity(&[TraceDigest]) -> Sensitivity`. `EventOrigin`, `TraceEvent`, `Divergence`, `full_digest`, `semantic_digest` and `first_divergence` are `pub(crate)`; no later step needs them outside the crate.
- **Sensitivity:** per scenario, distinct semantic digests across fresh seeds (corpus replays excluded). Exactly 1 over at least 32 fresh seeds is failure kind `insensitive`; fewer than 32 is not evaluated.

`host` stays: the world's node name (`host-0` for single-node scenarios). The gateway scenario's practice of packing an FNV digest into `cause` ends.

## `[REF]` `cargo dst` command surface (ADR-0397)

```
cargo dst [--seed S | --seeds N | --replay FILE] [--jobs J] [--only INVARIANT] [--twin-every N] [--validate-every N]
```

| Flag | Meaning |
|---|---|
| `--seed S` | One run with `RootSeed(S)` plus its twin check. No corpus replay, no sensitivity. Each result line carries the scenario's full digest. |
| `--seeds N` | Sweep: replay the corpus, then N fresh seeds derived from a fresh sweep root drawn from OS entropy, so every invocation explores new seeds. N seeds are explored whatever the host's speed; the invocation ends when every explored trace selected by `--validate-every` has its verdict. There is no wall-clock bound and no deadline (Decision 21, 2026-12-28; ADR-0400). § "Cadence". |
| `--replay FILE` | Replay one schedule file. Conflicts with `--seed`, `--seeds`, `--only`. |
| `--jobs J` | One bound on concurrent work: seeds in flight plus `quint test` processes in flight never exceed J (default: available parallelism). |
| `--only X` | Restrict scenarios and the corpus walk to one invariant. The argument is parsed by a clap value parser over `Invariant::from_str`, so an unknown or deleted name is clap's usage error (exit 2, valid names listed), never a runtime `eyre` error (exit 1). |
| `--twin-every N` | Twin-check every Nth fresh seed (`index % N == 0`); default 1. |
| `--validate-every N` | Validate the Quint trace of every Nth fresh seed (`index % N == 0`); default 1. **`0` turns Quint validation off**: no trace is validated (fresh, `--seed`, `--replay` or corpus entry), no startup probe runs, `quint` is not required and no `quint-*` or `refused` failure can occur. For `N >= 1`, corpus entries with a spec are always validated. |

`--seed`, `--seeds`, `--replay` are mutually exclusive; `--budget` does not exist, and passing it is clap's usage error (exit 2). Bare `cargo dst` runs one fresh seed from OS entropy. `OVERDRIVE_DST_SEED` and `--nodes` do not exist.

First stdout line: `seed: <S>` for a single run; `sweep root seed: <R>` for a sweep. Every per-seed result line names its seed. Corpus replays run first and print `corpus: <path> ok|FAILED`.

Exit status: **0** every check passed; **1** any DST failure (an invariant on a fresh seed or corpus entry, a twin mismatch, an insensitive scenario, an unreadable corpus entry, a harness composition error, a Quint rejection, a Quint tool error, a refusal); **2** usage error (clap's own: a bad flag, a conflict, an unknown `--only` name). The kind is in `summary.json`.

Failure block (stderr) keeps ADR-0006's shape (`dst: FAILED`, `seed`, `invariant`, `tick`, `host`, `cause`, `reproduce`) and adds `failure_file = target/dst/failures/<invariant>-<seed>.toml` when one was written. The `reproduce` line by kind: invariant, corpus, quint-rejected: `cargo dst --seed S --only <inv>` (a corpus failure: `cargo dst --replay <path>`); twin-mismatch: `cargo dst --seed S --only <inv>`, which runs the twin check; insensitive: `cargo dst --seeds 32 --only <inv>` (insensitivity is a property of the scenario and shows on any sweep of 32 or more seeds).

No per-push run (ADR-0400): no lefthook step runs DST. Nightly (scheduled job, replays the corpus in full and explores): `cargo run -p overdrive-sim --bin dst -- --seeds 5000 --jobs <all cores> --twin-every 16 --validate-every 1`; N = 5000 is a workflow value, not a binary constant, set from the wall time the first scheduled run reports and kept well inside the 170-minute job timeout (Decision 21, 2026-12-28). CI `dst` job (dispatch only, GH #402): `cargo run -p overdrive-sim --bin dst -- --seeds 32 --validate-every 1`; 32 is the sensitivity threshold, so the sweep always evaluates the sensitivity gate. `cargo dst` is the same command through the alias. `--validate-every 1` for both jobs is Decision 15 (2026-12-27).

### `summary.json` and artifacts

Directory `$CARGO_TARGET_DIR/dst/` (default `target/dst/`): `output.log`, `summary.json`, `failures/`, `quint/`. `summary.json` keeps every existing field (`.github/workflows/ci.yml` parses `.seed`, `.invariant`, `.tick`, `.host`, `.reproduce`, `.failing_invariant`, `.cause`) and adds:

| Field | Meaning |
|---|---|
| `sweep_root_seed` | sweep only |
| `seeds_run` | fresh seeds executed |
| `scenarios[].distinct_traces` | distinct semantic digests per scenario, sweep only |
| `failures[]` | `{kind, seed, invariant, reproduce, schedule}`; `kind ∈ invariant, corpus, twin-mismatch, insensitive, schedule-file, harness, quint-rejected, quint-error, refused`; `schedule` is the failure-file path when one was written |
| `quint` | `{version, traces_validated, not_validated}`; absent when no validated scenario ran. `not_validated` is an object from reason text to the number of traces not validated for it, `{}` when none: the library's reasons (`NotValidated`) only; the binary adds none |

## `[REF]` Failure file, corpus and shrink (ADR-0398, ADR-0399)

- A failing seed writes `target/dst/failures/<invariant>-<seed>.toml` (schedule file form) after shrinking; `<seed>` is the decimal per-seed `RootSeed`. A twin mismatch or insensitive scenario writes no schedule file.
- Promotion is manual: copy to `crates/overdrive-sim/dst-corpus/<invariant>/<descriptive-name>.toml` in the fix commit. The directory holds only schedule files whose `<invariant>` is in `Invariant::ALL`.
- Corpus replay: every sweep runs the corpus first; `--replay` runs one entry; a default-lane nextest test in `overdrive-sim` walks `dst-corpus/**` and replays every entry through `Harness::replay` (`host_pure` placement). A passing entry is green; a failing one red; an entry that does not parse is exit 1 (`schedule-file`) or a failing test, never skipped. The nextest test checks each entry's own checks only and never validates a Quint trace.
- Shrink: given a failing schedule and an oracle (a function from a candidate schedule to "the same invariant still fails by any cause"), for each row in order try the schedule without it; keep the removal if the oracle says yes; repeat until a full pass removes nothing. `heal` rows are never removed. When the original failure is a Quint rejection, a candidate counts as still failing only if its replay yields `Some(Ok(run))` (the schedule is plannable: every row on-spec and every guard held at apply) and Quint still rejects it; a candidate whose `spec_trace` is anything else is not a failure. The shrunk schedule is written; `seed` stays the original.
- Cost. Shrink runs only on failure, after the fresh seeds are explored; a Quint-rejection shrink costs at most rows × passes Quint invocations (one run each, 1.1 to 2.9 s measured). It runs after the N seeds and is outside the seed count: a failing sweep is already failed.

## `[REF]` Quint trace validation (ADR-0401, ADR-0402, ADR-0422)

A spec-covered scenario declares its spec binding and the mapping from each recorded effect to spec actions on its effect vocabulary, in the library, next to the world that records the effects (ADR-0422). The library derives, for each passing run, the spec actions and the projected expectation of every step. The `dst` binary renders that derived run into a Quint module, runs it and maps the verdict. The library names action and spec-path strings and nothing else of Quint; it spawns nothing and renders no Quint text.

### Where each piece lives

| Piece | Home |
|---|---|
| Spec runtime types and traits: `SpecBinding`, `SpecBound`, `SpecCoverage`, `SpecRun`, `SpecStep`, `DerivedStep`, `ActionCall`, `Arg`, `NotValidated`, `SpecEffect`, `SpecSelect`, `SpecState`, `SelectedAction`, `ActionDerivation`, `Stateless` | `crates/overdrive-sim/src/spec/mod.rs`, public as `overdrive_sim::spec`; it names no scenario and no spec |
| Derives `SpecEffect`, `SpecSelect`, `SpecState` | new proc-macro crate `crates/overdrive-sim-macros` (`crate_class = "adapter-sim"`, `integration-tests = []`; a dependency of `overdrive-sim` only), re-exported from `overdrive_sim::spec`; the expansion names `::overdrive_sim::spec`, so `overdrive-sim` declares `extern crate self as overdrive_sim;` |
| Volume vocabulary (`VolumeEffect`, `StartOutcome`, `LaunchClaim`, `ClaimRead`) and its binding | `crates/overdrive-sim/src/invariants/volume_launch.rs`, beside `VolumeWorld` |
| Gateway vocabulary (`GatewayEffect`, `ApplicationStatusRead`) and `GatewayRows` | `crates/overdrive-sim/src/invariants/gateway_application.rs`, beside the gateway world |
| Spec side: trace modules `vol_trace`, `app_trace` (the instance, the `t_<Name>` wrappers, `start_trace`, the projection), each in a file of its own beside the spec it wraps | `specs/quint/node-local-volume/vol_trace.qnt`, `specs/quint/public-ingress-gateway/app_trace.qnt` (§ "Spec-side contract"; Decision 5, 2026-12-27) |
| Chunk renderer, verdict parser, `quint` spawn, startup probe and canary, validation driver | the `dst` binary target only, `crates/overdrive-sim/bin/dst/` (§ "Where it lives") |

Deleted: `crates/overdrive-sim/src/spec_trace.rs` with `SpecTrace`, `VolumeStep` and `GatewayStep`; the binary's effect-to-action mapping module, its `Spec` enum and `spec_of_scenario`.

### The `spec` module

```rust
// overdrive_sim::spec: generic runtime types the derives expand against.

pub struct SpecBinding {                       // built by `#[derive(SpecEffect)]`; Debug, PartialEq, Eq
    pub file: &'static str,                    // repository-relative path of the `.qnt` file that declares `trace` (the trace file); the renderer imports `trace` from it
    pub owner: &'static str,                   // the spec module that declares the actions; the trace file imports it (§ "Spec-side contract")
    pub trace: &'static str,                   // the module a generated run imports (§ "Spec-side contract")
    pub start: &'static str,                   // the action every run begins with (`start_trace`); declared in `trace`, 0 arguments
    pub projection: &'static str,              // the `def` every `expect` calls; declared in `trace`
    pub ordinal: Option<SpecBound>,            // bound on every integer argument of every action
    pub budget: Option<SpecBound>,             // bound on the number of fault-budget actions
    pub bounds: &'static [SpecBound],          // further integer bounds a derivation reads
}
pub struct SpecBound { pub name: &'static str, pub value: u64 }   // `value` is read from the spec at compile time
impl SpecBinding { pub fn bound(&self, name: &str) -> Option<u64>; }   // looks `name` up in `bounds`

pub enum SpecCoverage { Uncovered, Covered(&'static SpecBinding) }

pub struct NotValidated(pub &'static str);     // Display: the reason; Clone, Debug, PartialEq, Eq

pub enum Arg { Int(u64), Bool(bool), Set(Vec<u64>) }                                  // Set is rendered ascending
pub struct ActionCall { pub name: &'static str, pub args: Vec<Arg>, pub budget: bool } // name: the spec action (`WlStart`), not its wrapper; budget: draws on the spec's fault budget
pub struct DerivedStep { pub actions: Vec<ActionCall>, pub expect: Option<Vec<Arg>> } // expect: the projection's arguments; `None`: the step's state is not compared (a step ending inside a gateway owner-restart window)

/// One scenario step: the effects observed while it ran, in observation order, and the state read at its end.
pub struct SpecStep<E: SpecEffect> { pub effects: Vec<E>, pub state: E::State }

pub struct SpecRun { /* private */ }           // Clone, Debug, PartialEq, Eq (over the binding and the derived steps)
impl SpecRun {
    pub fn derive<E: SpecEffect>(steps: Vec<SpecStep<E>>) -> Result<SpecRun, NotValidated>;
    pub fn binding(&self) -> &'static SpecBinding;
    pub fn steps(&self) -> &[DerivedStep];
    /// The steps as recorded, for the effect type `E`; `None` when the run was recorded for another type.
    pub fn recorded<E: SpecEffect>(&self) -> Option<&[SpecStep<E>]>;
}

pub trait SpecEffect: Clone + Debug + PartialEq + Send + Sync + 'static {
    type State: Clone + Debug + PartialEq + Send + Sync + 'static;
    type Derivation: ActionDerivation<Self>;
    const BINDING: &'static SpecBinding;
    /// The calls this variant's `#[spec]` attributes declare, in order; `None` for a `derived` variant.
    fn calls(&self) -> Option<Vec<ActionCall>>;
}
pub trait ActionDerivation<E: SpecEffect>: Default {
    /// The number of arguments `step` gives `expect`; the derive checks it against the projection's arity.
    const PROJECTION_ARITY: usize;
    fn step(&mut self, effects: &[E], state: &E::State) -> Result<DerivedStep, NotValidated>;
}
/// `ActionDerivation<E>` for every `E` whose `State: SpecState`: the step's actions are the `calls()` of its
/// effects in order; `expect` is `Some(state.args())`. An effect whose `calls()` is `None` (a `derived` variant) is
/// `NotValidated` under `Stateless`: M8 refuses a `derived` variant only when the binding names no `derivation`, so a
/// binding with `derivation = Stateless` written out, or a custom derivation that delegates to `Stateless`, reaches it.
pub struct Stateless;
pub trait SpecState { const ARITY: usize; fn args(&self) -> Vec<Arg>; }
pub struct SelectedAction { pub name: &'static str, pub budget: bool, pub bare: bool }
pub trait SpecSelect { const ACTIONS: &'static [SelectedAction]; fn selected(&self) -> &'static [SelectedAction]; }
```

`SpecRun::derive`: builds one `E::Derivation::default()` per run and calls `step` once per `SpecStep`, in order; a `NotValidated` from `step` ends the derivation with it. Then it enforces the binding: when `ordinal` is `Some(b)`, an `Arg::Int` above `b.value` in any call is `NotValidated`; when `budget` is `Some(b)`, more than `b.value` calls with `budget` set is `NotValidated`. The run records the steps it was given, so `recorded::<E>()` returns them.

The harness side:

```rust
// TimelineWorld (crate-private trait, crates/overdrive-sim/src/harness.rs)
const SPEC: SpecCoverage = SpecCoverage::Uncovered;
/// Called by the driver only when `SPEC` is `Covered` and the scenario passed; the driver builds
/// `InvariantResult::spec_trace` as `Some(world.spec_trace(rows))` then and `None` otherwise. A world that declares
/// `Covered` without overriding this reports `Err(NotValidated(..))` (an unimplemented coverage is visible, never a
/// silent `None`); the default is never reached by an `Uncovered` world.
fn spec_trace(&self, rows: &[Self::Row]) -> Result<SpecRun, NotValidated>;
// TimelineScenario
type World: TimelineWorld;
// crate root
pub fn spec_coverage(invariant: Invariant) -> SpecCoverage;   // an exhaustive match over `Invariant` with no wildcard arm: a scenario on the timeline driver yields `<<S as TimelineScenario>::World as TimelineWorld>::SPEC`, any other `Uncovered`
```

### Derives and their grammar

Every `#[spec(...)]` below is a helper attribute of the named derive. Keys other than those listed are rejected.

**`#[derive(SpecEffect)]` on an enum.** One enum-level attribute:

```
#[spec(file = "<repository-relative path of the trace file>", owner = "<module>", trace = "<module>",
       start = "<action>", projection = "<def>", state = <Type>
       [, derivation = <Type>]                    // default `::overdrive_sim::spec::Stateless`
       [, ordinal(bound = "<val>")] [, budget(bound = "<val>")] [, bounds("<val>", ...)])]
```

The enum has at least one variant, and every variant carries exactly one of these forms (each form once; a variant with two `#[spec]` attributes is rejected). A variant that performs several spec actions uses `select`, whose type lists them in a `then(...)` list:

```
#[spec(action = "<action>" [, args(<field>, ...)] [, budget])]   // one action; the call takes the args
#[spec(select = <field> [, args(<field>, ...)])]                 // the field's type derives `SpecSelect`; its calls take these args
#[spec(derived)]                                                 // the binding's derivation owns this variant's actions
```

`args` lists fields of the variant, in the action's parameter order; each field is a `u8`, `u16`, `u32`, `u64` (an `Arg::Int`) or a `bool` (an `Arg::Bool`). `budget` marks a call that draws on the spec's fault budget. The derive implements `SpecEffect` (`Derivation` is the `derivation` type, `BINDING` is built from the attribute with every bound read from the spec).

**`#[derive(SpecSelect)]` on a fieldless enum with at least one variant.** On every variant exactly one of:

```
#[spec(then("<action>" [, budget] [, bare]), ...)]   // actions in order; each is called with the parent's args unless `bare` (no arguments)
#[spec(none)]                                         // the variant performs no action
```

**`#[derive(SpecState)]` on a fieldless enum with at least one variant.** On every variant `#[spec(args(<literal>, ...))]` with `true`, `false` or integer literals, the same count on every variant: the arguments of the projection for that variant (`ARITY` is the count).

**What the derives read from the spec.** `file` is resolved against the repository root: the nearest ancestor of the **source file that contains the `#[derive]` invocation** (the local file of the call-site span, `proc_macro::Span::local_file()`, stable since Rust 1.88) that holds the directory `specs/quint`. That is the real source or fixture path in a normal build and under trybuild, whatever `CARGO_TARGET_DIR` is. The root is not read from any path baked into a build artifact (`env!("CARGO_MANIFEST_DIR")` in the proc-macro crate would bake an absolute path into an artifact that a target directory shared across worktrees can reuse, so the derive could read and `include_bytes!` another workspace's specs), and not from the compiling crate's runtime `CARGO_MANIFEST_DIR` (under trybuild with a target directory outside the checkout that directory has no `specs/quint` ancestor). A call-site span with no local file is a compile error naming that cause; there is no fallback root (`crates/overdrive-sim-macros/src/effect.rs`, `repository_root`). The scanner is lexical: it strips comments and recognises, inside `module <name> { ... }` blocks, `action <name>[(<params>)]`, `def <name>(<params>)`, `val <name>` or `pure val <name>` whose body is an integer literal (an `: int` annotation is allowed), and `import <module>[(<args>)].* from "<path>"`; a declaration's arity is its number of top-level comma-separated parameters. A construct it cannot read is refused, never guessed.

**The trace file and the owner file.** `file` names the *trace file*, which declares `trace`. The trace file imports `owner` with exactly one statement `import <owner>(<args>).* from "<relative path>"`; the derive resolves that path against the trace file's directory, appends `.qnt`, and that file is the *owner file* (one source of truth: the binding names no second path, so the trace file and the owner file cannot disagree). An action is looked up in `owner` (in the owner file), its wrapper `t_<Name>` and `start` in `trace` (in the trace file), the projection in `trace`, a bound in `trace` then `owner`. The path must be relative (`./` or `../`); a trace file that does not import `owner`, imports it more than once, or imports it from a non-relative path is refused (M15). A wrapper whose body spans lines is refused, not guessed. The expansion includes the bytes of both files, so editing either recompiles `overdrive-sim`; it re-runs no model check (§ "Spec-side contract").

### What the derives reject

Each row is a compile error naming the offending variant or key, the action, and the spec file where one is involved, and has a compile-fail fixture (`crates/overdrive-sim/tests/compile_fail/spec_<cause>.rs` and its `.stderr`, run by `crates/overdrive-sim/tests/compile_fail.rs`, default lane, trybuild; one fixture per cause listed).

| # | Rejected | Fixture cause |
|---|---|---|
| M1 | `file` names no readable file under the repository root | `file_missing` |
| M2 | `trace` is not a module declared in `file`; or `owner` is not a module declared in the owner file the trace file imports it from; or the owner file the import names is unreadable | `module_missing` |
| M3 | an `action` or `then` names an action not declared in `owner`; or `start` names an action not declared in `trace` | `action_unknown` |
| M4 | an action is called with a number of arguments other than its declared parameters (`start`: 0; a `then` action: the parent's `args` count, or 0 when `bare`) | `action_arity` |
| M5 | `projection` is not a `def` declared in `trace`; or its parameter count differs from `ActionDerivation::PROJECTION_ARITY` of the binding's derivation | `projection_unknown`, `projection_arity` |
| M6 | `ordinal`, `budget` or `bounds` names something that is not a `val` or `pure val` with an integer-literal body in `trace` or `owner` | `bound_not_literal` |
| M7 | a variant has no `#[spec]` form, or more than one (two `action`s, a `derived` with an `action`, two `select`s); an enum with no variants | `variant_unmapped`, `variant_mixed` |
| M8 | a `derived` variant while the derivation is the default `Stateless` | `derived_without_derivation` |
| M9 | `args(f)` or `select = f` names no field of the variant, or `args` names a field of any other type | `args_field` |
| M10 | `budget` on an `action` or `then` of a binding with no `budget(bound = ...)` | `budget_unbound` |
| M11 | a required key missing, an unknown or duplicate key in `#[spec(...)]`, or `derive(SpecEffect)` on anything but an enum | `binding_keys` |
| M12 | `SpecSelect`: a variant with no form, an enum with fields, or an enum with no variants | `select_shape` |
| M13 | `SpecState`: variants with differing argument counts, an argument that is not `true`, `false` or an integer literal, or an enum with no variants | `state_shape` |
| M14 | for an `action` or a `then` that names `<Name>`: `trace` declares no action `t_<Name>`; or `t_<Name>` has a parameter count other than `<Name>`'s in `owner`; or its body is not exactly the call of `<Name>` on its own parameters in order (`<Name>` when it has none, `<Name>(p1, ..., pn)` otherwise) | `wrapper_missing`, `wrapper_arity`, `wrapper_body` |
| M15 | the trace file does not import `owner`, imports it more than once, or imports it from a path that is not relative | `owner_import` |

M3, M4 and M14 also cover the actions a `SpecSelect` type names: the check runs where the select is used, because a `SpecSelect` type carries no spec. Each of M3, M4, M10 and M14 has a fixture for the `select` path as well as for the `action` path (`select_action_unknown`, `select_action_arity`, `select_budget_unbound`, `select_wrapper_missing`), and a wrapper whose body spans lines has its own fixture (`wrapper_body_multiline`; Decision 6, 2026-12-27). Each of M3, M4, M10 and M14 has a fixture for the `select` path as well as for the `action` path (`select_action_unknown`, `select_action_arity`, `select_budget_unbound`, `select_wrapper_missing`), and a wrapper whose body spans lines has its own fixture (`wrapper_body_multiline`; Decision 6, 2026-12-27). M14 is the only check the wrappers have at compile time: the wrapper is what a generated run calls (§ "Spec-side contract"), so the derive refuses a binding whose wrapper is absent or does not perform the action it is named for. The action names a derivation returns (`GatewayRows`) are strings in code, not attributes; their wrappers are required by § "Spec-side contract" and a missing one is found as a `quint-error` on the first real run. The checks of M5's arity and the select actions may be expressed as constant assertions; the observable contract is the compile error.

### Vocabularies and bindings

The attributes are the effect-to-action table; there is no other. Observation semantics are in § "Rules" below.

`crates/overdrive-sim/src/invariants/volume_launch.rs`:

```rust
#[derive(Clone, Debug, PartialEq, Eq, SpecEffect)]
#[spec(file = "specs/quint/node-local-volume/vol_trace.qnt", owner = "node_volume", trace = "vol_trace",
       start = "start_trace", projection = "vol_projects", state = ClaimRead,
       ordinal(bound = "TRACE_NA"), budget(bound = "TRACE_FB"))]
/// `alloc` is the scenario-local allocation ordinal, 1-based, in mint order.
pub enum VolumeEffect {
    #[spec(action = "Declare")]                              Declared,
    #[spec(action = "WlStart", args(alloc))]                 LaunchBegun { alloc: u32 },          // a `VmDriver::start` was spawned for the allocation
    #[spec(action = "LaunchEnsureCreate", args(alloc))]      EnsureCreated { alloc: u32 },        // the create call recorded at `SimVolumeBacking`
    #[spec(action = "LaunchEnsureActivate", args(alloc))]    EnsureActivated { alloc: u32 },      // the activate call recorded at `SimVolumeBacking`
    #[spec(select = claim, args(alloc))]                     ClaimObserved { alloc: u32, claim: LaunchClaim }, // the launch's own `claim_state` read
    #[spec(action = "VmmSpawn", args(alloc))]                VmmCreateAccepted { alloc: u32 },    // `Vmm::create` result at the recording double
    #[spec(action = "VmmSpawnFail", args(alloc))]            VmmCreateRefused { alloc: u32 },     // `Vmm::create` refused by the recording double: an injected create failure (`Seen::Failed` for that launch), observed once and passed to the effect log; a held-claim refusal is not this effect, it stays a charged failure, and any other typed start failure is not mapped
    #[spec(action = "GuestReady", args(alloc))]              GuestReady { alloc: u32 },
    #[spec(select = outcome, args(alloc))]                   StartReturned { alloc: u32, outcome: StartOutcome },
    #[spec(action = "VmmSigkill", args(alloc), budget)]      VmmKilled { alloc: u32 },            // recorded by the step that invoked `exit_process`/`kill`
    #[spec(action = "Drain")]                                ClaimDrained,                        // recorded by the step that invoked `drain`; none when already Free or a VMM is alive
    #[spec(action = "Reclaim", args(alloc))]                 OrphanReclaimed { alloc: u32 },      // the restart's reclamation ended a VMM of an earlier allocation
    #[spec(action = "NodeReboot", budget)]                   NodeRebooted,                        // one step: VMMs exited, pool rebooted, control plane restarted
    #[spec(action = "CpCrash", budget)]                      ControlPlaneRestarted,
}

/// Holder liveness read at the recording `Vmm` double.
#[derive(Clone, Copy, Debug, PartialEq, Eq, SpecSelect)]
pub enum LaunchClaim {
    #[spec(then("LaunchCheck"))] Free,
    #[spec(then("LaunchPoll"))]  HeldLive,
    #[spec(none)]                HeldDead,   // a dead holder before the launch bound is no step; the outcome that follows says what the launch did
}

/// What `VmDriver::start` returned. `BootDeadlineExceeded` is `VmStartFailure::BootDeadlineExceeded` (no READY within `VM_BOOT_DEADLINE`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, SpecSelect)]
pub enum StartOutcome {
    #[spec(none)]                                                                          Ok,   // the launch finished: its `GuestReady` was its own effect
    #[spec(then("DeviceSlow", budget, bare), then("LaunchPoll"), then("LaunchPoll"), then("LaunchHeldFail"))] HeldVolume,
    #[spec(then("LaunchUnavailable"))]                                                     VolumeUnavailable,
    #[spec(then("LaunchCmdFail", budget))]                                                 CommandFailed,
    #[spec(then("BootDeadline"))]                                                          BootDeadlineExceeded,
}

/// `VolumeBacking::claim_state`: `Err(NotFound)`, `Ok(Free)`, `Ok(Held)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, SpecState)]
pub enum ClaimRead {
    #[spec(args(false, false))] NotFound,   // projection `vol_projects(active, held)`
    #[spec(args(true, false))]  Free,
    #[spec(args(true, true))]   Held,
}
```

`crates/overdrive-sim/src/invariants/gateway_application.rs`:

```rust
#[derive(Clone, Debug, PartialEq, Eq, SpecEffect)]
#[spec(file = "specs/quint/public-ingress-gateway/app_trace.qnt", owner = "gateway_application", trace = "app_trace",
       start = "start_trace", projection = "app_projects", state = ApplicationStatusRead, derivation = GatewayRows, bounds("MAXG"))]
pub enum GatewayEffect {
    #[spec(action = "route_declare")]   RouteDeclared,
    #[spec(action = "route_withdraw")]  RouteWithdrawn,
    #[spec(derived)]                    StatusPublished(ApplicationStatusRead),  // an accepted `GatewayApplicationStatusRowV1` the owner published, seen through `ObservationStore::subscribe_all_events()`
    #[spec(action = "open_connection")] ConnectionOpened,
    #[spec(derived)]                    ConnectionClosed { generation: u64 },
    #[spec(derived)]                    GatewayShutdownBegan,  // the `restart-owner` row began the owner's shutdown (recorded at `begin_shutdown` with `Purpose::Restart`, after every row published before it); the final shutdown records nothing
    #[spec(derived)]                    GatewayRestarted,      // the successor owner was composed over the unchanged durable stores (recorded before it is composed: the rows it publishes follow)
}

/// A Gateway Application status row as the owner reports it: generation ids as the owner reports them, `draining` ascending.
/// Read at the end of a step through `GatewayStatusReads::application_status()` (`SpecStep::state`), and carried by
/// every accepted status row the owner publishes (`GatewayEffect::StatusPublished`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApplicationStatusRead { pub staged: Option<u64>, pub current: Option<u64>, pub draining: Vec<u64> }

/// The gateway's derivation (§ "Gateway derivation: `GatewayRows`"). `Default` is the empty derivation; there is no other public surface.
#[derive(Default)]
pub struct GatewayRows { /* private */ }
impl ActionDerivation<GatewayEffect> for GatewayRows { /* PROJECTION_ARITY = 2 */ }
```

The crate root re-exports `VolumeEffect`, `StartOutcome`, `LaunchClaim`, `ClaimRead`, `GatewayEffect`, `ApplicationStatusRead`, `SpecBinding`, `SpecCoverage`, `SpecRun`, `SpecStep`, `NotValidated` and `spec_coverage`; the rest is reached as `overdrive_sim::spec::<Name>`.

### The result of a covered scenario

`InvariantResult::spec_trace` is `Option<Result<SpecRun, NotValidated>>`. The driver sets it: `None` for a scenario whose `SPEC` is `Uncovered` and for a run that failed; for a passing covered scenario `Some(world.spec_trace(rows))`, which is `Some(Ok(run))` or `Some(Err(NotValidated))` (the `Option` lives on the result, not on the world's method: a covered world cannot answer "no trace", so `Validation` carries no untraced branch), the reason naming the cause: a row the spec has no action for, a guard that did not hold at apply, a lagged subscription, a derivation shape that cannot be classified, or a bound exceeded. The world's `spec_trace` builds the run with `SpecRun::derive` from the steps it recorded, never from its own bookkeeping.

Rules:

- An effect is an observation at the owner or its driven ports (a call recorded at `SimVolumeBacking`, a `Vmm::create` result, a `start` result), never the schedule row's intent. Fault hooks that do not log themselves (`exit_process`, `drain`, `node_reboot`) are recorded by the scenario's `apply` of the row that invoked them; the `heal` row records the effects of the clearing hooks it invokes.
- A step is the scenario's step; the state is read at its end, not after each effect (one step carries up to seven actions). A step with no observable effect (time passing) is not recorded.
- The projected state is read through the owner's accessors in § "Projection", never from the scenario's own bookkeeping.
- **When `spec_trace` is `Some(Ok(_))`.** Every row of the schedule is on-spec, every guard held at apply and the derivation succeeded; otherwise `Some(Err(NotValidated))`. Per row op: a workload or fault op with a spec action produces steps; time-passing rows, `heal`, and rows that only arm a fault whose effect appears on a later row produce no step and do not disqualify; a row that deliberately violates a spec guard (the second launch while the first runs, the single-writer attack) and a fault with no spec action (`SimVmm::inject_create_failure`) disqualify, and the attack stays in the catalogue. The decision is a pure function of the rows and apply-time guards, not a stored flag: a shrunk schedule that loses a disqualifying row is validated again.
- An effect variant that declares no mapping does not compile (M7); an effect whose action the spec's guards refuse is a rejected trace. DELIVER confirms every `#[spec]` attribute against the spec's guards on a real run; a variant that needs an action the spec lacks, or a guard it cannot satisfy, returns to DESIGN and is never mapped to a stutter.
- **Gateway effects come from the owner's published rows (ruling Q6, 2026-12-25).** The gateway scenario subscribes through the existing `ObservationStore::subscribe_all_events()` and records each accepted gateway application status row the owner publishes (`application.rs:1877-1919`; row type `GatewayApplicationStatusRowV1`, `overdrive-core/src/public_ingress.rs:1332-1347`) as `GatewayEffect::StatusPublished(ApplicationStatusRead)`, in observation order with the step's other effects (the row a withdraw publishes follows the step's `RouteWithdrawn`). The world numbers nothing: no probe token, no generation ordinal. Probe completion is not an effect, because production delivers no result for a superseded gate (`application.rs:1498-1502, :1616, :1667, :1944-1950`) and the fault-hook call is the schedule's intent, not an owner observation. There is no production change.
- **When a gateway run is `Some(Err(NotValidated))`.** A `SubscriptionEvent::Lagged` on the scenario's subscription (rows may be missing); a trace whose derivation (§ "Gateway derivation: `GatewayRows`") stages more than `MAXG` = 4 times (outside the spec instance; the planner bounds it, so this is a planner defect for a fresh plan); a row sequence the derivation cannot classify (for example a Current id that was never staged, or, inside an owner-restart window, a `ConnectionOpened`, a `RouteDeclared` or `RouteWithdrawn`, or a status that is not empty when the window ends; § "Gateway derivation: `GatewayRows`"). It is never mapped to a stutter and never reported as a Quint rejection.
- **A volume run with a boot-deadline start.** In addition to the row and guard rule above, a start that returned `StartOutcome::BootDeadlineExceeded` is on-spec: its `then("BootDeadline")` performs the spec's `BootDeadline` (§ "Volume derivation"), so such a run is validated and never dropped.

### Volume derivation

`VolumeEffect` uses the default `Stateless` derivation: a step's actions are the `calls()` of its effects in order and its expectation is `vol_projects` over `ClaimRead::args()`. `alloc` is the scenario's own allocation ordinal, so the library assigns no numbering. Every volume trace begins with `Declared` (`Declare` is the spec's first action after `init`).

`StartOutcome::BootDeadlineExceeded` performs `BootDeadline(a)` (`node_volume.qnt:406`; guard `canGuestReady`: the allocation is pending in boot with a live VMM; the action fails the launch, charged, terminates the VMM and leaves the claim to `Drain`). The VMM termination the driver performs at the deadline belongs to the action: it records no `VmmKilled` (that effect is only for a step that invoked `exit_process` or `kill`). `BootDeadline` is enabled only when the instance sets `BOOTBOUND = true`; the conformance main `vol_conf` sets `BOOTBOUND = false`, so `vol_trace` (§ "Spec-side contract") instantiates the spec with `BOOTBOUND = true`. This is an instance parameter of the existing spec; the spec's actions are unchanged. The safety of `BOOTBOUND = true` is model-checked by the main `vol_ok_boot` (`vol-safety-boot-tlc`, exhaustive TLC, `ci = false`) at `vol_ok`'s bounds (`NA = 4`, `LIMIT = 3`, `FB = 2`, `DVMAX = 2`, `REC = false`, the same `OPS`), the bounds `vol-safety-tlc` uses for `BOOTBOUND = false`. `vol_trace`'s own `NA = TRACE_NA`, `FB = TRACE_FB` and `LIMIT = 6` are not exhaustively checked: exhaustive TLC at `vol_conf`'s bounds (`NA = 6`, `LIMIT = 6`) did not finish within 2400 s.

### Gateway derivation: `GatewayRows`

`GatewayRows` is the derivation `GatewayEffect` names. It is the numbering authority: the world records rows and no numbering; `GatewayRows` assigns tokens and generation ids. It implements `ActionDerivation<GatewayEffect>` with `PROJECTION_ARITY = 2`; `expect` is `Some([Arg::Set(current gids), Arg::Set(draining gids)])`, the end-of-step state mapped through the id-to-gid map, and `None` for a step that ends inside an owner-restart window. It matches `GatewayEffect` without a wildcard arm, takes the calls of the variants that declare them from `calls()` (`declared` is called only for the three attribute-declared variants, whose `calls()` is always `Some`; a `None` there is a logic error: `unreachable!`), and reads the generation bound as `binding.bound("MAXG")`. Each unclassifiable shape below is a `NotValidated` whose reason names the shape.

One pass over the step effects in order, keeping the previous status row, the token counter `k` (starting at 0), and the map from owner generation id to token (the spec's `next_gid`). Tokens and gids are one numbering: the k-th stage creates token `k`, and generation id `x` staged by it is gid `k` until the next owner restart (below), which clears the map: generation ids are content-derived (`public_ingress.rs:740-741`), so the successor stages the same id for the same Route, and that stage is a new token and a new gid.

| Observation | Spec action |
|---|---|
| scenario start | `init` |
| `RouteDeclared` | `route_declare` |
| `RouteWithdrawn` | `route_withdraw` |
| a row's `staged` goes from `None`, or from another id, to `Some(x)` | `stage`; this is the k-th such transition, so its token is `k` |
| `staged` clears (`Some(x)` to `None`) and `x` is now `current` | `probe_result(k_x, true)` |
| `staged` clears, `x` is not promoted, and no `RouteWithdrawn` was recorded since the stage (a rejected promotion lands here too) | `probe_result(k_x, false)` |
| `staged` clears in the row that follows `RouteWithdrawn` | part of `route_withdraw`; no result |
| `staged` goes `Some(x)` to `Some(y)` | `stage` for `y`; no result for `x` (supersession) |
| an id in `draining` is absent from the next row | `retire(gid)` |
| `ConnectionOpened` | `open_connection` |
| `ConnectionClosed { generation }` | `close_connection(gid of generation)` |
| `GatewayShutdownBegan` ... `GatewayRestarted` (the restart window) | `restart_owner`, emitted at `GatewayRestarted`; every effect inside the window is absorbed |

**Owner restart (ruling Q8, 2026-12-26).** A restart is one environment event of the gateway, modelled by one spec action, `restart_owner`: the old owner's `GatewayHandle::shutdown` and the successor's composition. Its spec effect: `staged`, `current`, `draining` and `inflight` become empty, every lease becomes zero, `failed_rg` becomes 0; `route_on`, `route_gen` and `next_gid` are unchanged (the Route stays in intent, the successor's first `evaluate` reads it, and the gid numbering continues). Why one action and not several: the shutdown is one call of the handle whose internal order the world cannot observe. `retire_closed` runs only after `drain_then_force_join` and `join_connections` ended every admitted connection (`application.rs:651-686`), but the world records the forced `ConnectionClosed` effects when the shutdown task finishes (`gateway_application.rs:2182-2191`), after the rows the owner published during it. Splitting it into `route_withdraw` and `retire` would also be wrong on the spec's own terms: the shutdown does not withdraw the Route (`route_on` stays true; no `RouteDeclared` follows), and `close_for_shutdown` demotes a zero-lease Current to Draining (`application.rs:1483-1485`), where `route_withdraw` demotes only a leased one.

Mapping rules, in the pass:

- `GatewayShutdownBegan` opens the window; `GatewayRestarted` closes it and emits `restart_owner`. Inside the window every `StatusPublished` and every `ConnectionClosed` is absorbed: it maps to no action, and the numbering is not touched. A `ConnectionOpened`, `RouteDeclared`, `RouteWithdrawn` or a second `GatewayShutdownBegan` inside the window, or a `GatewayRestarted` with no open window, makes the trace unclassifiable (`Some(Err(NotValidated))`).
- At the window's close the status last seen in it (the previous row when the window held none) must be `staged: None, current: None, draining: []`, the postcondition of `close_for_shutdown` and `retire_closed` (`application.rs:1479-1496`, `:1462-1472`); otherwise the trace is unclassifiable. The pass then sets its previous status to that empty status and clears the id-to-token map. The `token` counter `k` and `next_gid` continue.
- A row with the same `staged`, `current` and `draining` as the previous status (the successor's `RouteAbsent` row after a withdraw, a change of `unavailable` only) maps to nothing.
- The successor's stage is an ordinary `stage` row after the window (its first `evaluate`, `application.rs:1392`).
- `SpecStep::state` is not compared for a step that ends inside the window (the owner is mid-shutdown, which the spec has no state for); it is compared for the step that holds `GatewayRestarted`, and for every step outside a window. The shutdown's own postconditions stay with the closing-report oracle, `check_shutdown_report_under`.

Spec and consumers: `gateway_application.qnt` gains the action `restart_owner` (guard `noPendingRetire`, effect above, `ConfStep` variant `restart_owner`), the named run `restart_owner_ends_connections_and_restages` (gid 1 promoted to Current and leased, `route_withdraw` demoting it to a leased Draining, `route_declare` and `stage` of gid 2 with a failed `probe_result(2, false)`, then `restart_owner` and a fresh `stage` that yields gid 3) and the hazard `restartKeepsLeases` (restart leaves the leases in place; `DrainRetainsUntilLeasesZero` is violated). The validation budget in `checks.toml` is 40 checks (4 safety + 10 hazards + 26 runs), which includes this one run and this one hazard, both `ci = true`. The conformance driver `crates/overdrive-gateway/src/application/quint_gateway_application.rs` maps `restart_owner` to a clean restart of the production composition (`GatewayHandle::shutdown`, then a successor owner built over the same durable stores) and drops its model-number-to-owner-id records, because the successor stages the same content-derived id again. No crash restart is modelled: no design claim rests on one. The pre-existing `failed_rg` rule stands: the successor's first `evaluate` clears any failed-candidate record, as every input that re-evaluates the owner does.

`SpecStep::state` (the end-of-step read through `GatewayStatusReads::application_status()`) is the per-step projection cross-check: the derived `expect` compares `current` and `draining`, as gids, against it after the step's derived actions.

### Projection

| Spec variable | Owner accessor | Source note |
|---|---|---|
| `node_volume`: `lv ∧ active` ⇔ claim ≠ `NotFound`; `claim ≠ 0` ⇔ `Held` | `VolumeBacking::claim_state(&WorkloadId)` (the mapping `quint_node_volume.rs` uses) | `SimVolumeBacking` is the named arbiter of the claim: the kernel's claim table is a driven-port fact the owner does not hold. Tier-3 pairing: `S-VOL-T3-04` (`crates/overdrive-host/tests/integration/volume_pool_backing.rs::claim_state_reports_held_free_and_not_found_as_the_kernel_does`, ignored until the guest-kit volume pool lands, as `quint_node_volume.rs` records beside its `sim-arbiter-ok` marker) |
| `gateway_application`: `st.current`, `st.draining` | `GatewayStatusReads::application_status()`, generation ids mapped to the gids the stage derivation assigns (§ "Gateway derivation: `GatewayRows`"), within the spec's `MAXG`; `staged` is read for the derivation and not compared | none: owner accessor; the projection is `app_projects` |

Not compared for `node_volume`: `alloc`, `exhausted`, `booting`. `VmDriver::live_allocations()` lists an allocation in every supervision phase (`vm_driver.rs:2377`) and `Driver::status` returns `Running` for `Starting` and `Live` alike (`:2265`), so neither separates the spec's pending from running; after a VMM exit the entry stays until `release_supervision` (`exit_observer.rs:321`, `action_shim/mod.rs`), which this world does not compose; and failed-versus-terminated is the exit observer's row write. A projection built from the scenario's own `start` outcomes would compare the model with itself. The spec still advances those variables from the action sequence, so every guard is checked. The narrowing is tracked in GH #413.

### Spec-side contract

Owned by the `quint-modeler`. Each bound spec has a trace module in **a file of its own** in the spec's subsystem directory (Decision 5, 2026-12-27; the trace module was first written inside the spec file, roadmap 05-03, and moves out). A trace module fixes the spec's instance, wraps the spec actions a recorded effect maps to, and defines the start action and the projection; it adds no invariant and no model-check run. Every name below is read by the derives (§ "What the derives reject"); a rename breaks the build of `overdrive-sim`.

**Trace files (pinned).**

| Binding | Trace file (`#[spec(file = …)]`) | Module | Owner file and module |
|---|---|---|---|
| volume | `specs/quint/node-local-volume/vol_trace.qnt` | `vol_trace` | `./node_volume` (`node_volume.qnt`), `node_volume` |
| gateway | `specs/quint/public-ingress-gateway/app_trace.qnt` | `app_trace` | `./gateway_application` (`gateway_application.qnt`), `gateway_application` |

- The file name is the module name plus `.qnt`, in the same directory as the owner file; a trace file holds exactly one module, the trace module, and no `step` relation.
- The trace file reaches the owner by the one statement `import <owner>(<instance args>).* from "./<owner file stem>"` (the form the spike proved, `spike/findings-trace-module-import.md`); the derive reads the owner file from that statement (§ "What the derives read from the spec"). No other file imports a trace file except the generated chunks.
- The owner file no longer declares `vol_trace` or `app_trace`, `TRACE_NA`, `TRACE_FB`, the wrappers, `start_trace` or the projection: they leave `node_volume.qnt` and `gateway_application.qnt` in the same change that adds the trace files, so the owner files' bytes and every check keyed on them change once, here, and never again for a trace edit. The owner files keep `MAXR`, `MAXG`, `MAXC`, the conformance mains and, for the gateway, the `restart_owner` action, run and hazard (§ "Owner restart"), which belong to the model.
- **Typecheck and model checks.** `cargo xtask quint typecheck` typechecks every `specs/quint/**/*.qnt` (`xtask/src/quint.rs`, `collect_qnt`), so both trace files are typechecked. They are listed in no `checks.toml` and are imported by no checked spec, so they belong to no model check: a check's input key is the sha256 of its own spec and the transitive closure of the specs it imports (`xtask/src/quint/evidence.rs`, `check_input_key`), and a trace file is in no check's closure. Editing a trace file (a wrapper, a cap, the projection) therefore re-keys no check and re-runs none; only a change to an owner file does. `cargo xtask quint verify-evidence` stays green after such an edit; the modeler confirms this on the change that moves the files.
- **Why a file per trace module (not a second `file`-like key, not the spec file).** Inside the spec file, any wrapper, cap or projection edit re-keyed every model check of the subsystem (a node-local-volume re-record took about one hour of metal). A separate file removes that coupling with no new key on the binding: `file` names the trace file, the owner file is read from the import the trace file already contains, so the binding cannot name an owner file the trace does not import, and the renderer's `import <trace>.* from "<path>"` keeps using `binding.file` unchanged.

**Why wrappers (ADR-0422, Q10; evidence `spike/findings-trace-module-import.md`).** A Quint import is not transitive: a module that does `import <trace>.*` sees the trace module's own definitions and none of the spec's actions, `st` or `Safety`, and no re-export of the instantiated spec compiles. So the trace module declares, for each spec action a recorded effect maps to, one action `t_<Name>(<params>): bool = <Name>(<args>)` with the parameters of `<Name>`, passed through in order; the generated run calls only these wrappers, `start_trace` and the projection. A spec action that no effect maps to (for volumes, for example, `OpStop`, `OpResume`, `Boot`, `GuestWrite`, `WorkloadRestart` and `StopAlloc`) has no wrapper. The trace module does not export the instance.

`vol_trace`, in `vol_trace.qnt`:

- Instantiates `node_volume` with `import node_volume(...).* from "./node_volume"` and no export, with the parameters of `vol_conf` (`OFF = Set()`, `REC = true`, `OPS` the full set, `LIMIT = 6`, `DVMAX = 2`, `TIMEFREE = false`), `BOOTBOUND = true`, `NA = TRACE_NA` and `FB = TRACE_FB`.
- `pure val TRACE_NA: int = 6` and `pure val TRACE_FB: int = 6`: the instance's allocation and fault-budget bounds, the caps of the binding's `ordinal` and `budget`. The fault-budget actions are the five that draw on the spec's `faults`: `VmmSigkill`, `DeviceSlow`, `LaunchCmdFail`, `CpCrash`, `NodeReboot` (`node_volume.qnt:44-46, 74`). Measurement (`spike/findings-trace-module-import.md`): over 159 volume traces from 300 seeds of each volume scenario, the largest allocation ordinal is 4 and the most fault-budget actions in one trace is 6, so `6` and `6` cover every observed trace; a fault budget of 2 or 4 rejects traces the planners produce, and an allocation bound above 6 only lengthens the one run that holds `CpCrash` then `Reclaim` (per run: 24.0 s at `NA = 4`, 40.5 s at 6, 91.9 s at 10, 125.5 s at 12; every other run 4.2 to 4.5 s). A trace over a cap is `Some(Err(NotValidated))`, never a rejection. The spike bound the instance with literals; whether the instance arguments may name the module's own `pure val`s is confirmed by 05-03's typecheck, and a refusal returns to DESIGN (the caps are then written once, as the literals the macro reads).
- `action start_trace = init`.
- One wrapper per mapped action, from the vocabulary in § "Vocabularies and bindings": `t_Declare`, `t_WlStart(a)`, `t_LaunchEnsureCreate(a)`, `t_LaunchEnsureActivate(a)`, `t_LaunchCheck(a)`, `t_LaunchPoll(a)`, `t_LaunchUnavailable(a)`, `t_LaunchCmdFail(a)`, `t_LaunchHeldFail(a)`, `t_DeviceSlow`, `t_VmmSpawn(a)`, `t_VmmSpawnFail(a)`, `t_GuestReady(a)`, `t_BootDeadline(a)`, `t_VmmSigkill(a)`, `t_Drain`, `t_Reclaim(a)`, `t_NodeReboot`, `t_CpCrash`; each `(a)` is the parameter `a: int`.
- `def vol_projects(active: bool, held: bool): bool`: `st.active == active and (st.claim != 0) == held and Safety`.

`app_trace`, in `app_trace.qnt`:

- Instantiates `gateway_application(OFF = Set(), REC = true)` with `import gateway_application(OFF = Set(), REC = true).* from "./gateway_application"` and no export.
- `action start_trace = init`.
- Wrappers `t_route_declare`, `t_route_withdraw`, `t_stage`, `t_probe_result(tok: int, ok: bool)`, `t_retire(gid: int)`, `t_open_connection`, `t_close_connection(gid: int)`, `t_restart_owner`: the actions the vocabulary and `GatewayRows` emit.
- `def app_projects(current: Set[int], draining: Set[int]): bool`: `st.current.map(o => o.gid) == current and st.draining.map(o => o.gid) == draining and Safety`.
- The bounds `MAXR = 3`, `MAXG = 4`, `MAXC = 2` stay in `gateway_application`; the binding reads `MAXG` there.

The `restart_owner` action and its run and hazard (§ "Owner restart") are part of the same modeler step.

### Generated module

- Written under `$CARGO_TARGET_DIR/dst/quint/<trace>/chunk-<k>.qnt`, `<trace>` being `SpecBinding::trace`; the trace file (`SpecBinding::file`) is imported in place by a relative path computed from the module's directory (a pure function). The renderer imports `trace` from `binding.file` exactly as before; only the file the value names changes, and the renderer never names the owner file.
- One module per chunk, holding runs of one binding only, at most **20** runs per chunk and per `quint test` invocation (evaluation is linear in runs per module over the measured range; a chunk's wall is a per-invocation fixed cost plus a per-run cost, and 20 reaches most of the amortisation of the fixed cost: `spike/findings-quint-chunk-throughput.md`). Runs are named `trace_1`…`trace_20` and selected with the anchored match `^trace_[0-9]+$`, so the spec's own runs never execute. The start action is named `start_trace`, not `trace_start`, because `quint test --match '^trace_'` would select `trace_start` and run it as a test; the match is also anchored to digits for the same reason.
- The module imports the binding's `trace` module (`import <trace>.* from "<path without extension>"`) and restates no instance parameter: the trace module owns them. A run is `<start>` followed, per step, by `.then(t_<Name>(<args>))` for each derived action (the wrapper of the spec action `<Name>`; `ActionCall::name` stays the spec action's name) and `.expect(<projection>(<args>))`; a step with no action is a bare `expect`, and a step whose `expect` is `None` renders its actions only. Arguments render as decimal integers, `true`/`false`, and `Set(a, b)` ascending (`Set()` when empty). Only the projection appears in an `expect`.
- A drift between the library's bindings and the spec fails the build; a drift the scanner cannot see (a typecheck error in the generated module) is reported as `quint-error`, never skipped.
- A passing chunk's files are deleted; a rejected chunk's module and `quint` output are kept under `failures/` beside the failure file.

### Verdict mapping

A pure function from (exit status, output, expected run names) to one verdict per run: pass, rejected, or tool error (unparseable output, a run missing from the report, a typecheck failure). A rejected run is failure kind `quint-rejected` of the scenario: seed, shrunk schedule file, spec and run name in `cause`, retained module and output under `failures/`, exit 1. A tool error is `quint-error`, is not attributed to a seed and is not shrunk. Validation runs only on traces whose scenario checks passed.

### `quint` missing or unfit (ADR-0402)

When the invocation includes a validated scenario and `--validate-every` is not `0`, before any seed runs the binary probes each binding involved (by `spec_coverage`; for `--replay FILE`, the file is read once by `ScheduleFile::read` and its binding is `spec_coverage(schedule.invariant())`, and a read or parse error is the replay's `schedule-file` failure with no probe, § "Schedule file"): `quint --version` is at least the pinned minimum **0.32.0** (the version V-6 measured; raised deliberately), and one generated chunk holding an accept canary and a reject canary yields exactly those verdicts. The canary is spec-agnostic: it names no action and no projection, only the binding's `trace` and `start`. The accept canary is the run `<start>.expect(true)`; the reject canary is `<start>.expect(false)`, which must be rejected as an assertion failure, not as a typecheck error. Any other outcome prints `dst: REFUSED quint: <reason>`, records kind `refused`, and exits 1. No validated scenario in the invocation, or `--validate-every 0`: no probe, no requirement.

### Where it lives

The spawn, the module renderer, the verdict parser, the startup probe and the validation driver are modules of the `dst` binary target only. The binding and the effect-to-action mapping are in the library (§ "Where each piece lives"); the library names action and spec-path strings, spawns nothing and renders no Quint text.

**The `dst` binary moves** from `crates/overdrive-sim/src/bin/dst.rs` to `crates/overdrive-sim/bin/dst/` (`.claude/rules/development.md` § "`src/` is production code"); `Cargo.toml` declares `[[bin]] name = "dst"`, `path = "bin/dst/main.rs"`, and `cargo dst` is unchanged. The Quint modules are `bin/dst/quint/mod.rs` (spawn, probe, canary, `validate_chunk`), `quint/render.rs` (the generic chunk renderer over `SpecRun`) and `quint/verdict.rs`. Beside them, by responsibility and with file names the crafter chooses: entry and exit status (`main.rs`), command line (clap `Args`, value parsers, `Mode`), seed execution and the sweep with its digest ledgers, corpus walk and replay, failure records and shrink drivers, summary and artifact writers, and the validation offering (which traces are offered, by cadence). `quint/` is the only place that spawns `quint`; the other modules reach it through `quint::Quint`.

**`cargo xtask conformance-lint`.** (a) The scan set gains `crates/*/bin/**`, so moving the binary out of `src/` does not take its files out of the lint. (b) `quint-cli-oracle` and `spec-without-quint-connect` do not fire on files of the `dst` binary target (`crates/overdrive-sim/bin/dst/**`); the same constructs elsewhere still fire. (c) `spec-without-quint-connect` does not fire on a string literal that is the value of the `file` key of a `#[spec(...)]` attribute; any other spec-path literal still fires, and `quint-cli-oracle` has no such exemption. The macro crate holds no spec-path literal; it reads the owner file's path from the trace file's import statement, so no second path literal exists anywhere in Rust. The exemption is unchanged by the move of the trace modules: the `file` literal now names a trace file, and the conformance drivers' `#[quint_test]`/`#[quint_run]` specs still name the owner files.

**`.claude/rules/testing.md` § "Quint conformance"**, bullet "Trace validation by a runtime tool is not conformance": add after its last sentence: "The runs it validates are derived in the library from a spec binding declared on the scenario's vocabulary (`#[spec(...)]`, ADR-0422); the library carries action names and spec paths, and the spawn stays in the binary target."

### Cadence

Every corpus entry whose scenario has a spec is validated on every sweep and replay (the corpus always runs in full). Fresh traces: every `--validate-every N`th seed. N is 1 for the nightly and the dispatched CI job (Decision 15, 2026-12-27); measured inputs are in `spike/findings-quint-composed.md`. Exploration is sized by seed count, `--seeds N` (Decision 21, 2026-12-28): the nightly runs `--seeds 5000`, the dispatched CI job `--seeds 32`. A count explores the same amount on any host, so nights are comparable; a wall-clock bound would make the amount depend on runner speed and validation cost, which is the dependence that forced a cost reserve, a validation deadline and a rule for work in flight, none of which exists. If N is too large for the runner, the failure is loud: the job timeout.

**Validation throughput (Decision 12, 2026-12-27).** Measured on the metal host in `spike/findings-quint-chunk-throughput.md` (quint 0.32.0, `substrate=native`, 64 logical CPUs):

- *Chunks validate concurrently.* The `dst` binary runs `quint test` processes concurrently, never more than `--jobs` at once (§ "Streaming validation" bounds them together with the sweep's seeds). Measured speedup of concurrent chunks of 10 is 12.0× (gateway) and 12.7× (volume) at 16 processes, with memory per process (about 190 MB gateway, 290 MB volume). The startup probe runs before the first seed and is unchanged; the corpus is validated in full.
- *At most 20 runs per chunk*, named `trace_1`…`trace_20`, with the match `^trace_[0-9]+$` unchanged. The per-chunk wall is linear in runs over the measured range (fit over 15 chunks per binding: gateway about 1.1 s + 0.155 s per run, volume about 3.4 s + 0.253 s per run); 20 runs reach most of the amortisation of the fixed cost (serial runs per second: gateway 3.95 to 5.03, volume 1.75 to 2.60), and 30 and 40 add little. Concurrent chunks larger than 10 are not measured; the fit is the estimate for 20.
- *A slow trace.* A trace in which `CpCrash` is followed by `Reclaim` costs 37 to 87 s alone, whatever the cap or the concurrency (8 of 84 distinct volume runs, 9.5 %). It adds to the nightly's wall time and the dispatched CI job's, and nothing cuts it short; no push run exists (Decision 13, ADR-0400). One `quint test` process runs a chunk's runs serially, so a chunk's wall is the sum of its runs, and a volume chunk of 20 holds about two slow runs on average (20 × 9.5 % = 1.9) and can hold more. Derived from the spike's per-run costs, not measured on chunks of 20: a chunk of 20 with two slow runs takes about 8.5 s + 2 × (37 to 87 s), roughly 80 to 180 s, and each further slow run adds 37 to 87 s. If slow runs were independent, about 3 volume chunks in 10 would hold three or more. A chunk holding slow runs is the longest unit of work in the invocation; it runs to completion.

**Streaming validation (Decisions 16 and 17, 2026-12-27; deadline clauses replaced by Decision 21, 2026-12-28).** Validation runs while the sweep runs, and the binary predicts no validation cost and holds no deadline. Decision 12's "validation does not overlap the sweep" and its budget reserve do not exist; the 20-run chunk cap and the bound on concurrency stand. Why: a reserve prices validation from per-binding constants that depend on the host, its CPU count and the Quint version, and a wall-clock-budgeted run measured at `--jobs 4` overran its 120 s budget by 63 s; sizing exploration by seed count (§ "Cadence") removes the dependence, so no reserve, deadline or overrun exists.

- *Hand-off.* The sweep's collector hands each trace to the validation queue as soon as the seed that produced it is absorbed: every `--validate-every`-selected fresh trace, every corpus entry's trace and a replayed file's trace. A trace that derived no run (`NotValidated` from the library) is queued like any other and answered without rendering or spawning, as before.
- *One bound, `--jobs`, over both kinds of work.* The J workers are the only threads that run seeds or `quint test`; each takes the next unit of work when it is free, so seeds in flight plus `quint test` processes in flight never exceed J. A worker takes a full chunk when one is queued, otherwise the next seed. Why one bound: seeds and `quint test` are both CPU-bound, so separate bounds would run up to 2J processes on J cores, slow both and hold up to J times 190 to 290 MB of Quint memory beside the sweep; taking a full chunk first keeps the queue, and the memory it holds, short and puts a trace's verdict early. No flag is added: `--validate-every` already states the share of seeds validated.
- *Chunk formation.* One queue per binding, in hand-off order. A chunk of exactly 20 runs of one binding is dispatched as soon as 20 are queued. A shorter chunk is dispatched only when no more traces can arrive, which is the final drain below, never because a worker is free: a one-run chunk pays the whole fixed cost (1.1 s gateway, 3.4 s volume against 0.155 s and 0.253 s per run) and would take a slot from a seed to do it. No trace is stranded: while seeds run, fewer than 20 queued runs of a binding wait for the next trace of that binding; when the sweep stops, the drain sends every remaining queue in chunks of at most 20, so a shorter chunk exists only in the final drain.
- *No deadline.* No seed, chunk or trace is skipped, held back or cut short for time (Decision 21, 2026-12-28). `--seeds N` explores exactly N fresh seeds; the corpus entries' traces, a replayed file's trace and every `--validate-every`-selected fresh trace are queued and judged, and the invocation ends only when each has its verdict. When the sweep (if any) stops, the drain validates everything queued, in chunks of at most 20 per binding, on at most J workers. The corpus replay stays sequential and runs before the sweep; its traces are queued first and dispatched by the sweep's workers, or by the drain when no sweep runs. The binary sets no timeout and makes no estimate: a chunk of 20 without a slow run takes 4 to 9 s; each `CpCrash`-then-`Reclaim` run in a chunk adds 37 to 87 s, and a volume chunk of 20 holds about two on average, so one chunk can take 80 to 180 s or more (derived from the spike, § "Cadence").
- *A hung `quint test`.* It runs to the job's timeout; no per-process timeout exists. `output.log` is written as the run goes (`Console::streaming`) and the nightly uploads `target/dst/` with `if: always()`, but the binary prints Quint verdict lines only in `conclude()`, after the drain. A hang during the sweep therefore shows as the last seed line printed. A hang during validation shows as seed lines followed by nothing, and no chunk is named. `summary.json` is written only at the end, so it is absent.
- *Results and determinism.* Every queued trace receives exactly one verdict (validated, rejected, tool error, or not validated for a library reason); verdicts are stored under the trace's key (origin, scenario) as they arrive. The report is built after the drain from the stored verdicts, sorted by key: files by path, then seeds by their `RootSeed` value, then scenario name. Console lines, the failure list, the tool-error deduplication (first by key) and the `not_validated` counts are produced from that order, never from completion order. A trace's verdict kind depends on the trace alone, not on which chunk carried it, the order of completion or `--jobs`; only a chunk's tool error, the run label `trace_<k>` in a rejection's cause and the retained file names depend on the chunk's composition. The set of traces judged is the set of selected traces, a function of the seeds explored and the invocation's flags, never of timing.
- *Faults.* A panic in a chunk's worker and a `quint test` tool error stay that chunk's tool error: each run of the chunk gets `ToolError` (as `validations_of` and the `catch_unwind` around the chunk do today), the worker lives on, and a tool error is attributed to no seed. A tool error does not stop the other chunks.
- *Shrink.* The shrink oracle keeps its synchronous single-process validation of one candidate trace, outside the sweep.
- *Pinned surface (`dst` binary; internals are the crafter's).*
  - `summary.json` `quint` and the `QuintReport` behind it: `{version, traces_validated, not_validated}` as in § "`summary.json` and artifacts". `not_validated` holds only the library's `NotValidated` reasons; the binary has no reason of its own, so no `"budget exhausted"` constant exists. The console line per not-validated trace keeps its form `quint: <scenario> <origin> not validated: <reason>`; the closing line `quint <version>: <v> validated, <n> not validated` counts every reason.
  - Deleted: `QUINT_BATCH_WALL_ESTIMATE`, `batch_wall_estimate`, `validation_reserve`, `Validation::derived`, and `run_bounded` with its tests. No per-binding cost field, constant or table exists anywhere.
  - `Quint::validate` (the multi-trace chunker) is deleted. `Quint::validate_chunk(&self, runs: &[&SpecRun], retain: bool) -> Vec<Validation>` is the one-process unit the workers run (at most `MAX_RUNS_PER_CHUNK` runs of one binding; a panic or tool error is returned as `ToolError` per run). The shrink oracle validates its one candidate with `validate_chunk(&[&run], false)`, synchronously, in one process, outside the sweep.
  - `Limit` is deleted with `Limit::admits`, `Limit::chunk_admitted`, `Limit::Budget`, `parse_budget`, the `--budget` field of `Args`, `Validation::pace_by` and the sweep's pace (limit, start) state. What remains is the sweep's seed count, `--seeds N`, a plain `u64`: seed index `i` starts iff `i < N`, so exactly N fresh seeds run (the first-seed exemption existed only for the budget), and a fresh trace is eligible for a chunk whenever it is queued. The mode group is `seed | seeds | replay`.
  - `Validation::offer_seed`, `offer_file` and `conclude(self, outcome, console)` keep their roles: the offers hand to the queue, `conclude` drains and reports. `Validation::new(quint, every, jobs)` is unchanged.
  - `--jobs` help text states the combined bound. `--budget` does not exist; passing it is clap's usage error (exit 2).

### Cost budgets (ADR-0422)

- **Derivation.** `SpecRun::derive` runs for every passing covered scenario, whatever `--validate-every` is: one pass over the recorded steps, no I/O, allocation proportional to the number of actions. It must stay within noise of a scenario run; the whole-sweep measurement (V-3) records it, and a derivation that shows up there is a defect to fix, not a flag to add.
- **Quint run.** Measured with the wrapper shape and the pinned caps (`spike/findings-trace-module-import.md` and `spike/findings-quint-chunk-throughput.md`, metal, quint 0.32.0): one `quint test` process takes about 1.1 s + 0.155 s per run for a gateway chunk and about 3.4 s + 0.253 s per run for a volume chunk (a chunk of 20: about 4.2 s and 8.5 s); a run in which `CpCrash` is followed by `Reclaim` costs 37 to 87 s alone, in any chunk, and a chunk's wall is the sum of its runs (a volume chunk of 20 holds about two such runs on average, so about 80 to 180 s; derived, not measured on chunks of 20; it adds to the nightly's wall time and the job timeout bounds it; no push run exists, Decision 13). Chunks validate concurrently, at most `--jobs` at once; a concurrent batch of chunks of 10 takes about 3 s (gateway) to 7 s (volume) at 16 processes, with about 190 MB (gateway) and 290 MB (volume) of memory per process. Raising `TRACE_NA` raises only the Reclaim run (per run: 40.5 s at 6, 63.6 s at 8, 125.5 s at 12), so a cap change needs a new measurement and user approval (§ "Spec-side contract").
- **Build.** The derives read four files at compile time (each binding's trace file and its owner file) and recompile `overdrive-sim` when any changes.
- **Model-check re-keying.** A trace edit (a wrapper, a cap, the projection) re-keys no model check: trace modules live in their own files, which no check's spec imports (§ "Spec-side contract", Decision 5, 2026-12-27). Before the move, any such edit re-keyed every check of the subsystem (about one hour of metal for node-local-volume). The move itself re-keys the checks once, because the trace modules leave the owner files.
- **Every-change CI.** `vol-live-start` (node-local-volume, 156.6 s measured) is `ci = false`, as the earlier two slow checks are; it is over the two-minute rule for `ci = true` (Decision 9, 2026-12-27).
- **Validation.** One default-lane trybuild test binary with the fixtures of § "What the derives reject" (including the `select`-path, multi-line-wrapper and `owner_import` fixtures); no new model-check run (the trace modules are typechecked only; the Q8 action, run and hazard are the approved 40-check ledger of § "Owner restart"); no new lane, feature or xtask subcommand. Validation throughput (concurrent chunks, 20 runs per chunk) is pinned in § "Cadence" (Decision 12), and its overlap with the sweep in § "Streaming validation" (Decisions 16, 17 and 21); no time reserve, deadline or per-binding cost estimate exists. The nightly's cost is N seeds (`--seeds 5000`), not a wall-clock allowance; its wall time varies with the host and is reported by the run, and N is set from the first scheduled run's report, well inside the job timeout. *Wall-time estimate at N = 5000 (derived, not measured).* Inputs are the metal-box figures in `deliver/streaming-validation-measurement.md` and `spike/findings-quint-chunk-throughput.md`: the sweep costs about 1.5 worker-seconds per seed, validation about 0.45 to 1.0 worker-seconds per validated trace, and a seed yields about 2.5 traces. That is roughly 2.6 to 4.0 worker-seconds per seed, so 13,000 to 20,000 worker-seconds in total. On a 4-vCPU runner that is about 54 to 83 minutes; on a 2-vCPU runner about 108 to 167 minutes, which is borderline against the 170-minute job timeout. The first scheduled run sets N; the estimate does not change N = 5000. The Quint memory held beside the sweep is at most `--jobs` processes of about 190 to 300 MB each, and that bound includes the sweep's own workers.

## `[REF]` Catalogue disposition (ADR-0393)

27 of 46 leave the catalogue; the 19 scenarios above stay.

### Leaving the catalogue (27)

Rule (ADR-0393, as ruled 2026-12-09): coverage that exists by name in the owning crate means deletion alone, and coverage in the `integration-tests` lane counts; real content with no equivalent gets its test in the same change; a vacuous or tautological check is deleted outright, and where the property it names is real and uncovered a real test of that property (not a copy of the check) is added; a per-event or steady-state property of an existing scenario folds into it (#25, #37, #38). DISTILL verified the coverage by name for every row below (`distill/test-scenarios.md` § 7); the dispositions here are the ruled outcome. Moves of #3, #6, #8, #9, #10, #12, #16, #17, #20, #21, #32, #34, #40 are deletion-only where the owning crate already has the test by name; DELIVER names it in the commit.

| # | Invariant | Disposition |
|---|---|---|
| 1 | `single-leader` | vacuous (true by construction; no Raft in tree): deleted outright, no replacement (ruling 2026-12-09) |
| 2 | `intent-never-crosses-into-observation` | vacuous (scans an empty snapshot): deleted; the trybuild coverage `testing.md` mandates (`overdrive-core/tests/compile_fail.rs`) is the coverage by name |
| 3 | `snapshot-roundtrip-bit-identical` | `overdrive-store-local`: `testing.md` already mandates the snapshot-roundtrip proptest; delete if it exists by name, else add |
| 6 | `entropy-determinism-under-reseed` | `overdrive-sim` `SimEntropy` unit or proptest |
| 7 | `at-least-one-reconciler-registered` | vacuous (a constant): deleted outright, no replacement (ruling 2026-12-09) |
| 8 | `duplicate-evaluations-collapse` | `overdrive-core` `eval_broker` |
| 9 | `broker-drain-order-is-deterministic` | `overdrive-core` `eval_broker` |
| 10 | `reconciler-is-pure` | `overdrive-reconcilers` |
| 11 | `dispatch-routing-is-name-restricted` | vacuous (checks a loop the harness wrote): deleted; the real dispatch test `overdrive-control-plane/tests/acceptance/runtime_convergence_loop.rs::eval_dispatch_runs_only_the_named_reconciler` is the coverage by name (integration-lane coverage counts) |
| 12 | `intent-store-returns-caller-bytes` | `overdrive-store-local` |
| 13 | `job-scheduled-after-submission` | vacuous (empty inputs): deleted; `overdrive-control-plane/tests/integration/workload_lifecycle/submit_to_running.rs::submitted_job_reaches_running_via_simulated_vm_driver` is the coverage by name (integration lane counts) |
| 14 | `desired-replica-count-converges` | vacuous (empty inputs; no multi-replica logic exists): deleted outright, no replacement (ruling 2026-12-09) |
| 15 | `no-double-scheduling` | vacuous (empty inputs): deleted outright, no replacement (ruling 2026-12-09) |
| 16 | `view-store-roundtrip-is-lossless` | `overdrive-control-plane` `view_store` proptest |
| 17 | `bulk-load-is-deterministic` | the check is type-guaranteed (two reads of one `BTreeMap`), but the property is real and uncovered: one real test is added in the ViewStore owner, `overdrive-control-plane/tests/integration/redb_view_store.rs::bulk_load_returns_targets_in_key_order_regardless_of_write_order` (real redb, so the `integration-tests` lane): writes several targets in a scrambled order, `bulk_load`s twice and across a reopen, asserts every load iterates in `TargetResource` key order and equals the written views (ruling 2026-12-09) |
| 19 | `backend-set-swap-atomic` | tautological: deleted; the property on `EbpfDataplane` stays at Tier 3 (`overdrive-dataplane/tests/integration/atomic_swap.rs`) |
| 20 | `maglev-distribution-even` | `overdrive-core` `maglev` proptest |
| 21 | `maglev-deterministic` | `overdrive-core` `maglev` |
| 22 | `reverse-nat-lockstep` | deleted; covered by `overdrive-sim/tests/sim_dataplane_reverse_nat_per_proto.rs` plus the shrink-and-restore destination test in `sim_dataplane_service_endpoint_ownership.rs` (`distill/test-scenarios.md` § 7) |
| 23 | `sanity-checks-fire-before-service-map` | vacuous (code under test is a local helper): Tier 2/3 own the real one; delete |
| 25 | `hydrator-idempotent-steady-state` | folded into #24 |
| 32 | `workflow-terminal-status-projection` | `overdrive-control-plane` `workflow_runtime` |
| 34 | `workflow-step-terminal-short-circuits` | `overdrive-control-plane` `workflow_runtime` (static: one run, one outcome, no schedule) |
| 37 | `supervised-vm-survives-every-tick` | folded into #39 as a per-event safety check |
| 38 | `vm-reclamation-idempotent-steady-state` | folded into #39 as its post-convergence check |
| 40 | `ending-in-flight-is-never-reclaimed` | `overdrive-reconcilers` `vm_reclamation` proptest |
| 41 | `service-backend-keys-are-disjoint` | deleted; covered by the destination test `sim_dataplane_service_endpoint_ownership.rs::a_service_naming_an_endpoint_another_service_owns_is_refused_and_changes_nothing`; R-59 on `EbpfDataplane` stays at Tier 3 |

Mechanics per check, in one change: delete the `Invariant` variant, its `ALL` entry, `as_canonical` arm, `FromStr` arm, dispatch arm and evaluator; settle its coverage as above. `Invariant::from_str` then rejects the name. Moved tests are default-lane (`host_pure`); a moved test that needs `SimClock` for `overdrive-reconcilers` is an integration test under that crate's `tests/`.

## `[REF]` Workflow terminal publication (ADR-0403, ADR-0404, ADR-0405, ADR-0406, ADR-0407)

A reported workflow terminal outcome never changes (ADR-0403); every infrastructure failure of an instance's journal is retried in place and never reaches the body (ADR-0404); `start` claims before it loads (ADR-0405); the redb adapter heals by dropping and lazily reopening its database (ADR-0406); a retried append is idempotent by journal length (ADR-0407). Owner: `WorkflowEngine` (`crates/overdrive-control-plane/src/workflow_runtime/`). Resolves DISTILL's open item U-14. Research: `docs/research/orchestration/workflow-terminal-persistence-failure-research.md`.

**Premise.** The failed-append state is produced by `workflow-journal.redb` failing a commit on the node's own disk (full, I/O error), or by the process dying between the `Terminal` append and the row write; both are Overdrive's own failures on the appliance. No production workflow is registered today (`WorkflowRegistry::new()` is empty), so the path is reached on a live deploy once a first-party workflow ships; the contract holds regardless of which workflow does.

### Behavioural contract

Existing signatures are unchanged except for the additions under "Pinned interface surface" below. Postconditions on the engine, observable through the ports:

- **P1.** A `WorkflowTerminal` row for correlation C is written only with a status equal to the first `Terminal` entry in the journal of `WorkflowId::for_correlation(C)`, and only after that entry was returned `Ok` by `append` or was loaded by `start` under the claim.
- **P2 (T1).** If appending the decided `Terminal` fails, the instance stays live (its claim in `live_instances()` is held), no row is written, the journal is not re-driven, and the engine retries appending the same decided status by the retry mechanism below. When the append succeeds the row is written and the claim released in the existing order.
- **P3.** `start` on a journal that holds a `Terminal` writes no `Started`, builds no cursor, spawns nothing, and republishes the journaled status. A failed row write after a durable `Terminal` ends the task and releases the claim; the next `start` republishes.
- **P4.** The sequence of `WorkflowTerminal` rows ever written for C, across any number of process restarts, holds at most one distinct status, and the journal of C holds at most one `Terminal` entry.
- **P5 (B1, the order inside `start`).** `start` resolves the workflow, takes the instance claim (`ClaimSet::try_claim`; `None` means a task is live and `start` is a no-op), and only then loads the journal. The terminal check (P3) and the drive use that load, made under the claim. A load error releases the claim through the guard. The claim is held during a republish and released when it ends. The `Started` append in `start` is excluded from P6: it runs on the caller's task before any task exists, so a failure returns the error to the caller and releases the claim, and the reconciler's resync pass re-issues `StartWorkflow`.
- **P6 (ADR-0404).** For every journal append the engine or `ctx` makes for an instance (a `ctx` await-op record, a signal notification, `RetryAttempted`, `Terminal`) and for the journal reload a re-drive performs, a **retryable** failure (classification below) is retried in place, holding the claim, by the retry mechanism below. The `ctx` op does not return, the body does not advance, and a reload-parked drive decides no status and does not invoke the body, until the operation succeeds or the engine requests shutdown. The body never observes an infrastructure persistence error and none becomes a terminal status. A **deterministic** failure on a `ctx`-op or `RetryAttempted` append, or on a reload, ends the instance as `Failed { Explicit }`. A deterministic failure on the `Terminal` append is also terminal for the retry: it ends the retry with the error event, the instance publishes nothing, and the claim is released; it is never retried forever (the status is serialisable by construction, so this is a defect surfaced loudly, not a path expected to run). The retry of an append is idempotent: the append contract is stated once, in "Journal port contract and redb recovery" § 2.
- **P7 (shutdown).** `WorkflowEngine::request_shutdown` is called by `run_server`'s shutdown in the stage after the `convergence` stage completes and before the `emit_drain` stage begins, so no emitted action can start a task that has not seen the signal. **Pinned observable (user approval 2026-12-18):** the call is one shutdown stage named `workflow_engine`, emitted with the existing stage-event convention (`tracing::debug!`, no explicit target, so the default module-path target of `overdrive_control_plane`; the event `name` and the `stage` field are what the convention keys on): `name: "serve.shutdown.stage_begin", stage = "workflow_engine"` immediately before the `request_shutdown` call, and `name: "serve.shutdown.stage_complete", stage = "workflow_engine"` immediately after it returns. No other fields. The pair is emitted after `serve.shutdown.stage_complete` with `stage = "convergence"` and before `serve.shutdown.stage_begin` with `stage = "emit_drain"`, on every `ServerHandle::shutdown` (the engine exists whether or not any instance is waiting). **Test obligation:** a composition-root test (`overdrive-control-plane`, `integration-tests` lane, in-process `run_server` then `ServerHandle::shutdown`) captures the `serve.shutdown.*` events and asserts the order `stage_complete(convergence)`, `stage_begin(workflow_engine)`, `stage_complete(workflow_engine)`, `stage_begin(emit_drain)`. No engine accessor on `ServerHandle` and no new public API. Every instance waiting in a retry ends at the retry's next sleep boundary: no `Terminal` appended, no row written, the claim released, the journal unchanged by the shutdown; the next process re-drives it from the journal. An append already in flight is not interrupted and is not awaited: it may complete after the task has ended, and the journal decides on restart (a durable entry stays durable; an absent one is re-driven). Residual (WA3): sole-writer holds only because no new engine is built over the same journal in the same process after a shutdown or crash; an in-flight `spawn_blocking` closure of the old engine can complete after its task ends. A task not waiting in a retry is unaffected. Residual: a hung (not failing) fsync is neither retried nor interrupted, so the instance waits on it; the engine does not bound it.
- **P8 (budget).** The time an instance spends waiting in an append or reload retry is excluded from `elapsed` in the ADR-0065 § 4 `max_duration` gate (`elapsed = now - window_started_at`): the gate's `elapsed` is the wall time between the retry-window start and now, less the total retry wait accumulated within that window. Within one process lifetime a disk fault therefore does not become `BudgetExhausted`. Residual: the accumulated wait is in memory, so across a restart during an outage the pre-crash wait counts in `elapsed`. The retry wait consumes none of `max_attempts`, `max_duration` or the step's `RunRetryPolicy`.

**Journal error classification (pinned at the port contract; WA1).** The journal adapter distinguishes **retryable** infrastructure errors from **deterministic never-succeed** errors, and never maps every failure to a retryable kind. The `JournalStore` port contract (rustdoc, per `development.md` § "Trait definitions specify behavior") states for each error kind whether re-attempting the same call can succeed, and the engine branches on that kind with an exhaustive match, so a new store error variant forces a decision. The classification rule and the variants are in "Journal port contract and redb recovery" below (ruling 2026-12-18).

Contract shape: terminal publication is **bounded-change**. Declared mutation universe: the instance's journal (one appended `Terminal`, plus the entries the body's own `ctx` ops append), the row for C, the live claim for C. Assertion mechanism: the DST oracle below and the conformance driver.

**Retry mechanism (T1, pinned).** One mechanism for every append in P6; its internal form is the crafter's, its observable parameters are pinned:

| Parameter | Value |
|---|---|
| First wait | 1 s |
| Growth and cap | doubles per consecutive failure of the same append, capped at 60 s |
| Jitter | each wait is drawn uniformly from [wait/2, wait] from a retry-private entropy stream, separate from the stream handed to the workflow body through `ctx`, so a fault-dependent retry count never changes body-visible randomness; the wait parks on the injected `Clock` |
| Limit | none: no attempt count and no deadline; the wait resets to 1 s for the next append |
| Error event | `tracing::error!` (target `overdrive::workflow_engine`) on the first failure and then at most once per 60 s of elapsed clock time per instance; fields `workflow_id`, entry kind, attempt count, elapsed, the store error; the message says that the append (or reload) of the named journal entry failed, that the journal store at `workflow-journal.redb` is being reopened and the operation retried, and to check the device holding the node's data directory for I/O errors; the store error carries the OS cause. It gives no "free space" advice: the spike did not show that freeing space makes a retry succeed |
| Shutdown | the wait is raced against the engine's shutdown signal with the signal checked first; only the sleep is cancelled. The append future is never dropped mid-flight, so no state is partial across the `await`; the retry holds only clones of the entry and ids (cancel-safe) |

`std::fs`/redb work stays inside the existing `spawn_blocking` of the journal adapter; the retry adds no blocking call.

**Pinned interface surface (R-API, approved 2026-12-18).** (1) `WorkflowEngine::request_shutdown(&self)`: synchronous, idempotent, cancels the engine-owned `CancellationToken` the retry observes; it does not abort or join tasks. `ServerHandle::shutdown` calls it at the stage named in P7. (2) One engine-internal variant on each of `WorkflowCtxError` and `WorkflowDriveError`, `Halted`, carrying no data: the `ctx` op records it in the same slot and parks the body as it does for `TransientStep` (ADR-0065 amendment 2026-06-07 point 3), and the drive ends with no status and no re-drive. It never reaches the body and is never projected to a terminal. How the cursor receives the clock, entropy and signal, and the retry error event's fields, are pinned below (review-round pins, 2026-12-17); everything else about how they are shared inside the engine is the crafter's.

**Review-round pins (2026-12-17; details inside the approved ADR-0404 decisions, not new rulings; closes DISTILL U-22 to U-25).**

*U-22, retry error event fields.* The event is `tracing::error!(name: "workflow.journal.retry_failed", target: "overdrive::workflow_engine", ...)` with these structured fields, asserted by name and value, never by message text:

| Field | Value |
|---|---|
| `workflow_id` | the instance's `WorkflowId`, `Display` form |
| `correlation` | the instance's `CorrelationKey`, `Display` form (the engine supplies it to the retry owner; it cannot be recovered from `workflow_id`, whose mapping folds characters) |
| `entry_kind` | `&'static str`: the `as_str` label of the entry kind being appended (`terminal` for the `Terminal` entry; the label of the matching entry variant otherwise, from a label enum per rust.md), or `reload` for a journal reload |
| `attempt` | `u32`, consecutive failures of this one operation, `1` on the first event |
| `elapsed_ms` | `u64`, injected-clock time from this operation's first failure to this event, `0` on the first event |
| `journal_file` | the constant file name `workflow-journal.redb` (the `JournalStore` port exposes no path and this pin adds no accessor or engine constructor parameter; the full path is `<data_dir>/workflow-journal.redb` and `data_dir` is in the boot log) |
| `error` | the `JournalStoreError`, `Display` form (carries the OS cause) |

The event is emitted on the first failure and then at most once per 60 s of injected-clock time per instance (unchanged); a deterministic failure on the `Terminal` append emits one event with the same fields (`attempt` is the number of failures so far) and ends the retry.

*U-23, how the retrying cursor gets its clock, entropy and shutdown signal.* The engine builds one cursor per drive and passes the three inputs by value in one public struct, `JournalRetryEnv { clock: Arc<dyn Clock>, entropy: Arc<dyn Entropy>, shutdown: CancellationToken }`, added as a final parameter to both `JournalCursorHandle` constructors: `new_with_channels(..., retry: JournalRetryEnv)` and `new(journal, workflow_id, replay_buffer, retry: JournalRetryEnv)`. There is no default and no builder (development.md: a dependency is required at the call site). The engine fills it per drive with: its own injected `Clock`; an `Entropy` that is the engine's retry-private stream (never the stream handed to the body through `ctx`); and a clone of the engine-owned `CancellationToken` that `request_shutdown` cancels. `new` stays as the constructor for raw-context callers (the replay-equivalence harness, evaluators #5 and #31, and the older engine replay tests); they migrate in the same change by passing an env built from the test's own `SimClock` and seeded `Entropy` and a fresh, never-cancelled token. Single cut: the 3-argument `new` is deleted, not kept beside the 4-argument form. The cursor's internal use of the env is the crafter's.

*U-24, `CExtSet` payload.* No spec change. `ExtSet(s)` is guarded by `s != cur.ext` over the two-value domain {`Completed`, `Failed`}, so the only enabled payload is always the other value and the toggle the driver performs is exactly the modelled transition; no payload can be distinguished that the model lets differ. The spec and its recorded evidence are unchanged and no model check was re-run. If the `ext` domain ever grows a third value, `CExtSet` takes the value as payload in the same revision.

*U-25, oversized value in R-1.* R-1 item (e) drops the oversized-value case. A value above redb's size limit cannot be produced by a workflow body: entries are bounded `ctx` results and fixed-shape records, and no production path builds a 3 GiB entry, so the `Unusable` mapping for it is a defensive classification with no reachable producer (design.md "Ground the premise"). The classification rule stays as written; DISTILL removes `an_oversized_value_is_unusable_and_not_retried` unless a cheap producer exists. R-1 (e) keeps the not-a-redb-file case.

**Affected port contracts (the rustdoc pins the crafter writes, per `development.md` § "Trait definitions specify behavior").**
- `JournalCursor::record_*`: the postcondition "returns `Err(JournalRecord)` when the durable append failed" becomes: returns `Ok` only after the entry is durable and the cursor advanced; `Err(JournalRecord)` only for a deterministic failure (classification above); a retryable failure never returns, it is retried in place; `Halted` on shutdown. The cursor does not advance on any `Err`.
- `WorkflowCtxError::JournalRecord`: documented as the deterministic case only.
- `JournalStore::append` and `load_journal`: the rustdoc states the contract of "Journal port contract and redb recovery" § 2 (it replaces the ADR-0066 § 4 sentence that a failed append is unobservable). The caller of `load_journal` in a re-drive never converts a retryable error to a status; `start`'s own load keeps returning the error to its caller (P5).
- `WorkflowEngine::start`, `join_all`: `start` order per P5; `join_all` rustdoc states it does not return while an instance waits in a retry and that it holds the engine's task-set mutex across its joins.
- ADR-0065 point 4 and § 4 retry bookkeeping: see the ADR-0065 amendment. A failed `RetryAttempted` append and a retryable reload failure no longer converge to `Failed`.

Point 4 of the ADR-0065 amendment 2026-06-07 is narrowed, not deleted: it keeps projecting `NonDeterministic`, `Serialize`, `Deserialize`, `Signal`, `ActionChannel` and the deterministic `JournalRecord`; the infrastructure `JournalRecord` arm is gone.

**Observation-row write guard (decided: none).** No conditional write is added; reasoning in ADR-0403 alternatives. `I_PUBLISHED_TERMINAL_NEVER_CHANGES` and `I_ONE_TERMINAL_ENTRY` check it.

What an operator sees while an append fails: the instance reads as running (live claim, no terminal row), as for any other instance in flight. No new status or field. The failure is the rate-limited structured error event above. Per `development.md` § "A convergent record cannot answer 'did it happen'": the failed append is a fault of the journal store, not an occurrence of the workflow, so it gets no durable surface of its own (a surface in the store that is failing could not be written).

### Journal port contract and redb recovery (ADR-0404, ADR-0406, ADR-0407; user ruling 2026-12-18, option a)

Evidence: `spike/findings-redb-poison.md` (metal run `0cfae28795b553b337b6a543`, native, kernel 7.0.0-48, redb 2.6.3). A redb call that fails poisons its `Database`: every later `begin_write` returns `PreviousIo`; dropping the `Database` and opening a fresh one heals it with committed data intact; and a `commit` that returned `Err` was fully durable in 2 of 13 injected faults.

**1. Error classes on `JournalStoreError` (pinned; the engine matches exhaustively, so a new variant forces a decision).**

| Variant | Class | A repeat of the same call can succeed |
|---|---|---|
| `Io(std::io::Error)` | retryable | yes, once the disk heals |
| `Encode(String)` | deterministic | no |
| `Decode(String)` | deterministic | no |
| `Unusable { message }` (new) | deterministic | no |

`FsyncFailed { message }` is removed: its only producers are `SimJournalStore`'s injection (and a test double in `workflow_runtime/quint_terminal.rs`), which now return `Io` (an `io::Error` whose message says the fsync failed); the redb adapter never produced it. `EntryTooLarge` and `StepOverflow` are not variants: an oversized value and the `u32` entry-count overflow are `Unusable`.

**Classification rule (the contract; the redb mapping follows it).** `Io` and `PreviousIo` from a redb call, and an `Io` from an open other than kind `InvalidData`, are retryable and map to `Io`. `TableDoesNotExist` on a load is an empty run, not an error. Every other redb error is deterministic and maps to `Unusable`, including any variant redb adds later (redb's error enums are `#[non_exhaustive]`, so the adapter's classifying match ends in a catch-all that maps to `Unusable`): corruption, a poisoned lock, table-type and table-state errors, an upgrade or repair failure, a value the store refuses by size, an `Io` of kind `InvalidData` raised by an open (the file is not a redb file), and the `u32` entry-count overflow of an instance's journal. `Io` is reserved for failures a repeat can cure: no adapter maps a deterministic cause to it, and none maps an infrastructure cause to a deterministic variant. `LockPoisoned` is `Unusable` like the rest: the engine ends the instance (or, for the `Terminal`, publishes nothing) with the loud error event of P6; it is not fail-stop.

Residual: redb checks structure, not page contents, so real corruption is not reliably reported; undetected corruption surfaces, if at all, as a `Decode` error of an entry, which is deterministic.

**2. Port contract and the caller's idempotent retry (ADR-0407). This is the one statement of the append contract; P6, "Affected port contracts" and the README point here.** `append`: a retryable `Err` leaves no partial entry but MAY have committed the whole entry; a deterministic `Err` wrote nothing. `load_journal`: any `Err` changes nothing. The method signatures are unchanged. The engine holds one count `p` of the total entries in the instance's journal: the length it loaded plus every append made for the instance by the engine or `ctx`, of any kind (an op result, `RetryAttempted`, a notification, the `Terminal`). It is not the `ctx` command cursor, and the engine and cursor share it. After a retryable append error and before every re-attempt it reloads the instance's journal (the reload retries the same way):

- the run holds `p` entries: append again;
- the run holds `p + 1` entries: the earlier attempt committed; treat it as success and write nothing;
- any other length: the retry ends as a deterministic `JournalStoreError::Unusable` with the `workflow.journal.retry_failed` event (the length is persisted state, never a panic, rust.md). The claim makes the engine the sole writer of the instance's journal (WA3), so the length is reachable only when the journal file is replaced or lost. No entry equality is checked.

The first attempt of an append does not reload. No conditional append is added to the port (ADR-0407 alternatives): reload-then-append is not a check-and-act race under a sole writer, and a crash between the reload and the append is the ordinary crashed-instance re-drive from the journal. `RedbJournalStore::open` creates the file only on the first open (mode 0600); a reopen after an `Io` failure does not create, so a vanished file is a retryable `Io` (NotFound), not a fresh empty journal.

**3. `RedbJournalStore` adapter contract (ADR-0406).**
- *Ownership.* The adapter owns its `Database` exclusively in a slot behind one `parking_lot::Mutex` (rust.md), empty or holding the open database. No `Arc<Database>`, transaction, table or range borrow leaves a call. Every operation (`append`, `load_journal`, `probe`) runs start to finish inside one `spawn_blocking` closure that owns the guard; nothing awaits while the guard is held. Operations on different instances serialise. While a repair runs (the first call after a failure), other callers wait on the guard inside blocking-pool threads; the journal is small, so the wait is short and bounded by one repair.
- *Lazy reopen.* Every call first opens the database when the slot is empty (through the construction below); a failed open returns a retryable `Io` and leaves the slot empty. On a retryable failure (the classification rule) from any redb call of the operation (`begin_write`, `begin_read`, `open_table`, an insert or range step, `commit`), in this order: end the attempt's transaction and drop every borrow of it (an uncommitted write transaction aborts); with none alive, drop the `Database` (never with a write transaction open: the drop blocks), leaving the slot empty; return the error as `Io`. The operation is not re-run inside the call: the engine's backoff supplies the retry (ADR-0404), so there is one retry mechanism, and a failed open is simply another failed attempt. The repair a poisoned drop forces is a full scan at the next open, about 0.8 ms per MiB (10 ms at 17 MiB, 109 ms at 129 MiB, 422 ms at 514 MiB, spike), paid by the first call after the failure, inside the engine's backoff; the journal holds only workflow instances' entries, so it stays small.
- *No drop for deterministic errors.* A call that fails with a deterministic class (table 1) returns it and keeps the database.
- *Probe.* `probe` runs once at boot under the same guard, does not drop the database on failure, and any failure refuses startup with `health.startup.refused` (wire, then probe, then use; ADR-0066 § 4). Its stage errors carry the classified `JournalStoreError`.
- *Construction (replaces `RedbJournalStore::new(Arc<Database>)`).* The production public surface is `RedbJournalStore::open(path: impl Into<PathBuf>) -> Result<Self, JournalStoreError>`, create-or-open (as `Database::create` is today). The factory form `open_with<B: redb::StorageBackend>(open_backend: impl Fn() -> std::io::Result<B> + Send + Sync + 'static) -> Result<Self, JournalStoreError>` is `pub(crate)`: `open` is `open_with` over redb's `FileBackend` for the path, so production and the in-crate failing-backend test (R-1) construct and reopen through one code path. `open_with` calls the factory for the first open and again for every reopen. Callers migrate in the same change: `node_adapters.rs` (the journal at `<data_dir>/workflow-journal.redb`), the `lib.rs` test helper, and the three integration tests that call `new`. In `node_adapters.rs` a failed `open` converts through a dedicated `#[from]` variant of `ControlPlaneError` carrying the typed `JournalStoreError`, never `ControlPlaneError::internal(...)` (rust.md "never flatten a typed error"; the existing `ViewStoreBoot` is the shape). The module documentation that describes a shared handle with the `ViewStore` is stale and is corrected by the crafter (production already uses a separate file).

**4. `SimJournalStore` contract.** It models the same semantics. While `inject_fsync_failure` is armed every `append` returns `Io` (an `io::Error` whose message says the fsync failed) and every `load_journal` returns `Io` too, as real redb's poisoned handle does: a landed `Terminal` is therefore not observable, and so not published, before the heal. Each failing append independently either landed (the entry is durable at the next step, exactly as a successful append would store it) or did not (nothing changes). With landing on, the outcome is drawn per failing append from a `ChaCha8Rng` seeded by the scenario's `journal_landing_seed` draw (a `[draws]` key, § "Schedule file"; drawn from the `faults` stream and persisted only for the scenarios whose oracle checks landing, #33 and #35), so a seed sweep exercises both outcomes and a replay reproduces them. For every other scenario that declares `journal-fsync-failure` (#5, #30, #31) the store is constructed with landing off: a failing append never lands, no seed is drawn and no `[draws]` key is written. The probe under injection still refuses with no residue; `clear_fsync_failure` restores normal appends and loads and keeps entries that landed. No new hook and no new fault class: the existing hook gains the behaviour and the construction carries the seed or landing-off (the exact constructor shape is test support and DISTILL's). The seed draw and the `[draws]` key are required by this ruling and covered by it. A failing journal read is not otherwise injected by DST; the read-poison and reload-retry path is covered by obligation R-1.

**5. Obligation R-1 (real redb over a failing storage backend; DISTILL authors it).** An in-crate test module of `overdrive-control-plane` under `crates/overdrive-control-plane/src/journal/` (`#[cfg(all(test, feature = "integration-tests"))]`, `#[overdrive_test(host_pure)]`: a temp directory, no node-global state) builds the `pub(crate)` `RedbJournalStore::open_with` over a test-local `StorageBackend` that wraps redb's own `FileBackend` (real file, real `flock`) and fails the k-th matching operation of one kind (write, sync_data, read) once, from a fault plan the test holds in an `Arc`; the factory returns a fresh wrapper over the same plan on every (re)open. The probe `spike-scratch/dst-redb-poison-recovery/` is the model. It proves, per fault kind: (a) the failing call returns `Io`; (b) the next call succeeds and every entry committed earlier survives; (c) a fault that landed the entry (sync failure after the write) followed by the reload-then-append retry (length `p + 1`) leaves exactly one copy, and a fault that did not land leaves exactly one after the retry; (d) one persistent-fault-then-heal case: a persistent fault returns `Io` from every call including the reopens (consecutive reopens never produce `DatabaseAlreadyOpen` from the adapter's own drop-and-open), and after the plan clears the next call succeeds; (e) a file that is not a redb file refuses `open` with `Unusable`, not retried (the oversized-value case is dropped, review-round pin U-25). There is no 100-cycle cohort and no partial-write or `set_len` fault kind. The failing backend enters through the `pub(crate)` factory constructor; there is no `cfg(test)` branch, feature flag or hook in production code, and nothing new is public.

### Lifecycle Gate Ownership

| Signal or state | Owning component | Promise it makes | Inputs that may gate it | States it must not gate |
|---|---|---|---|---|
| `Terminal` journal entry | `WorkflowEngine` | the instance's outcome is decided and durable | the engine's decided status; `JournalStore::append` result | the live claim of other instances; the reconciler's re-emit decision |
| `WorkflowTerminal` observation row | `WorkflowEngine` (writer); `WorkflowLifecycle` (reader) | the instance's outcome is final and will not change | a durable `Terminal` (G-1) | `has_live_task` of any instance; the row of another correlation |
| live claim (`live_instances`) | `WorkflowEngine` | a task is driving or finishing this instance | `ClaimSet::try_claim` | the terminal row (the claim drops after it, ADR-0064 § 5, unchanged) |

### Gate G-1 — terminal publication

- **Existing evidence:** ADR-0064 § 5 (claim dropped after the terminal write), ADR-0065 § 3 (journal `Terminal` re-published losslessly by the short-circuit), ADR-0066 § 4 (append durable before return). Production path: reconciler `StartWorkflow` -> action-shim -> `WorkflowEngine::start` -> spawned task -> `drive_to_terminal` -> `journal.append` -> `obs.write`.
- **Owner:** `WorkflowEngine`.
- **Promise:** the row appears only when the same status is durable in the journal.
- **Affected state:** the `WorkflowTerminal` row for the correlation.
- **Failure projection:** append error: no row, claim held, retried (P2, P6). Engine shutdown during the retry: no row, claim released with the task, journal unchanged (P7). Row write error: no row, `Terminal` durable, claim released, republished by the next `start`. Duplicate `start` for a live instance: no-op (claim). Duplicate `start` that arrives after the original finished: loads under its own claim, finds the `Terminal`, republishes, appends nothing (P5). Malformed or undecodable journal: `LoadJournal` error from `start`, claim released, as today. Timeout: none; there is no deadline on the append (it ends with the fault or the shutdown; P2). Disconnect: not applicable (single node).
- **Explicitly unaffected:** the reconciler's states and wake model, `has_live_task` for other instances, the retry budget and re-drive decision (ADR-0065 § 4: `max_attempts`, `max_duration`, the step's `RunRetryPolicy`; the append retry is a different, infrastructure-level wait and consumes none of that budget, P8), the `Started` append in `start` (P5), the projection of the non-journal ctx infra kinds, workflow bodies.
- **Ordering:** body decides -> `Terminal` append `Ok` -> row write -> claim release. No timeout budget is consumed or multiplied.
- **Counterexample (why the gate sits at the journal, not at the row or the body):** the body decides `Completed`, the row is published, the disk then fails the `Terminal` append and the process dies; the re-drive (external steps now behave differently) decides `Failed`. Gating at the body's decision, or leaving the row ungated, publishes a status the instance later leaves. Separately, the stale duplicate `start` (trace 7) shows why the terminal check belongs under the claim.
- **Evidence lane:** pure/unit (engine over `SimJournalStore` and `SimObservationStore`), seeded simulation (#33, #35), Quint conformance. No Tier 3: no kernel behaviour is claimed. The assumption that a failed append leaves no partial entry and may have committed (WA1) is the `JournalStore::append` contract; it is discharged by the `SimJournalStore` both-outcome contract test and by the real-redb recovery test (obligation R-1 below, integration lane over a real redb file).

Boundary scenarios (design.md): gate available — row appears after the append (run `happy_path_publishes_after_durable_terminal`); unavailable — no row, instance live (`failed_terminal_append_then_restart_keeps_the_terminal`, `failed_terminal_append_retried_after_heal_publishes_the_same_status`); unrelated state — a second instance's claim and row are unaffected (DST-3); late success — a retried append after a restart cannot overwrite a journaled terminal (`I_ONE_TERMINAL_ENTRY`; the append happens only for a journal with no `Terminal` loaded under the claim); disconnect/reconnect — a restart rebuilds engine and row store, the journal decides (`crash_between_append_and_row_write_republishes_from_journal`); duplicate start while the claim is held — a no-op (`duplicate_start_while_the_claim_is_held_is_a_noop`); step-result append failing — the body parks and the append retries, no infra terminal (`step_append_failure_parks_the_body_and_retries_in_place`); a fault that lands between the body's decision and the `Terminal` append — the decided status is retried, nothing published (`failed_terminal_append_*`); feature disabled — no workflow is registered in production today (`WorkflowRegistry::new()` empty), the path is not reached on a live deploy and the pre-feature path has no other switch.

### Formal protocol model

`specs/quint/workflow-terminal/` (the README states the abstraction, actions, invariants, checks, hazards and assumptions WA1 to WA8; one state machine for ADR-0403, ADR-0404, ADR-0405 and ADR-0407, one hazard each). Check verdicts and the run that produced them are recorded only in `specs/quint/workflow-terminal/evidence/`. A failed reload on re-drive is the existing park of a task whose store is faulty (the same abstract state and actions as a failed step append), so the reload adds no variable, action, run or hazard. A graceful engine shutdown is modelled as `Crash` (P7). A failed `Terminal` append may have committed (ruling 2026-12-18): the model's `AppendFail` has two outcomes (nothing, or the `Terminal` durable with the task still parked), the retry is idempotent when it had landed (ADR-0407; task-local `landed`, model-only), and the hazard `wt-hazard-retry-not-idempotent` removes the idempotence and shows a second `Terminal` entry. The model abstracts the length comparison as the `landed` flag. A failed step-result append that committed is a successful step append followed by the retry's reconcile, so it adds no state. The adapter's drop and lazy reopen (ADR-0406) is unmodelled: it is the environment healing (WA6, WA7).

| Scenario | Named run on `wt_conf` (DISTILL `#[quint_test]` pin) |
|---|---|
| happy path: publish only after the durable `Terminal` | `happy_path_publishes_after_durable_terminal` |
| a fault lands after the body decided, before the `Terminal` append; restart; the next drive's outcome is the one reported | `failed_terminal_append_then_restart_keeps_the_terminal` |
| the same fault, healed: the retry publishes the same status | `failed_terminal_append_retried_after_heal_publishes_the_same_status` |
| step-result append failure parks the body and retries in place | `step_append_failure_parks_the_body_and_retries_in_place` |
| duplicate start while the claim is held is a no-op | `duplicate_start_while_the_claim_is_held_is_a_noop` |
| crash between append and row write republishes from the journal | `crash_between_append_and_row_write_republishes_from_journal` |
| a `Terminal` in the journal is never re-driven | `terminal_in_journal_is_never_redriven` |
| the failed `Terminal` append had committed; the retry appends no second entry | `failed_terminal_append_that_committed_is_idempotent_on_retry` |

ADR-0405's interleaving (stale load, original finishes, claim republishes) is covered by its hazard on the fine instance; it has no driver pin because no driving port reaches it. The interleaving is proven by the engine acceptance test `crates/overdrive-control-plane/tests/acceptance/workflow_start_claims_before_loading.rs::a_second_start_during_a_stale_load_cannot_append_a_second_terminal` and by the Quint run `workflow_terminal_duplicate_start_while_the_claim_is_held_is_a_noop`. DST-6 races a second `start` against a first, but the sim journal never yields, so on the paused runtime the second `start` is always a claim no-op; DST-6 checks the one-terminal-entry invariant under that race.

**Conformance projection (pinned).** The owning crate's driver (`overdrive-control-plane`, `src/workflow_runtime/`, `#[cfg(all(test, feature = "integration-tests"))]`) holds a real `WorkflowEngine` over `SimJournalStore`, `SimObservationStore`, `SimClock`. Compared state: `journal` <- first `Terminal` entry of `JournalStore::load_journal(&WorkflowId)` (status projected to Completed/Failed). Gap surfaced for DISTILL: while the append fault is armed `SimJournalStore::load_journal` fails by contract (§ 4), so the port cannot yield `journal` at the states a named run compares with the disk faulty (the landed-`Terminal` run's first `expect`); how the driver reads the sim's stored entries at those states is test support, DISTILL's to shape (no production API, and no hook added by DESIGN); `row` <- `ObservationStore::workflow_terminal_rows()` for the correlation; `live` <- `WorkflowEngine::live_instances()` contains the correlation. Model-only, never projected: `ever`, `tcount`, `landed`, `diskFaulty`, `obsFaulty` (the driver sets them through the hooks), `ext` (the scenario's external-step switch), the task phases, `pend`, the fault budgets, `conf_step`. No Sim adapter feeds a projected variable.

**Action to driving port (pinned).** `StartSettle` -> `WorkflowEngine::start`, then settle the paused runtime; `StartSettleTermFault` -> `WorkflowEngine::start`, then settle, with the scenario's workflow body arranged (test-local, DISTILL's) to call `SimJournalStore::inject_fsync_failure` after its last `ctx` op and before it returns, so the fault lands between the decision and the `Terminal` append; if no body-local arrangement reaches that point through the existing hook, DISTILL surfaces the gap rather than adding a hook; `StartSettleTermFaultLanded` -> the same call sequence, with the store's landing draw arranged (DISTILL's test-local construction of `SimJournalStore` with a `journal_landing_seed` whose first failing append lands) so the failed `Terminal` append is durable; the plain `StartSettleTermFault` arranges a seed whose first failing append does not land; `StartLive` -> `WorkflowEngine::start` for a live instance (a no-op), then settle; `HealSettle` -> `SimJournalStore::clear_fsync_failure`, then advance the injected `SimClock` in bounded steps and settle the paused runtime after each step, until the instance is quiescent or the total advance passes the pinned cap of 300 s of logical time (each step at most the 60 s retry cap; never one unbounded advance, never `join_all`); `ObsHealSettle` -> `SimObservationStore::clear_write_failures`; `DiskFail` -> `SimJournalStore::inject_fsync_failure`; `ObsFail` -> `SimObservationStore::inject_write_failure`; `Crash` -> drop the engine and its tasks and build a new `WorkflowEngine` over the same journal store and a fresh observation store (a graceful shutdown is `request_shutdown` followed by the same rebuild); `ExtSet` -> the scenario's external-step behaviour switch. No new hook on any adapter.

### DST oracle (resolves U-14)

Scenarios #33 and #35 (both declare `journal-fsync-failure` and `observation-write-failure`; no class change). Existing hooks, with the both-outcome semantics of `SimJournalStore::inject_fsync_failure` pinned in "Journal port contract and redb recovery" (a failed append may or may not have landed, drawn per failing append from the `journal_landing_seed` draw); no new hook. The landing draw is made only for #33 and #35, whose oracle checks landing; #5, #30 and #31 construct the store with landing off (a failing append never lands; no `journal_landing_seed` is drawn), and while a fault is armed `load_journal` fails retryably in every scenario that declares the class. DISTILL re-verifies the #5, #30 and #31 oracles against that load behaviour and against landed appends being off for them.

- **New workload op `restart-engine`** (pinned name; no `fault-` prefix, no `attack`): the process-death model above. It is a scenario workload row, not a fault class; the schedule file's row enum for #33 and #35 gains it.
- **DST-1 stability:** subscribe to the observation store's events from world build, across every `restart-engine`. Every `WorkflowTerminal` row observed for the correlation, ever, carries one status.
- **DST-2 durability order:** after every event, if a row exists for the correlation then the journal's first `Terminal` equals it.
- **DST-3 unaffected:** a second instance driven alongside keeps its own row and claim through the first's append failure.
- **DST-4 progress:** after `heal`, the instance reaches exactly one `Terminal` entry and the row equals it, with the instance settled by advancing the logical clock in bounded steps past the retry cap (the heal row is part of every schedule, so this holds only conditional on the heal, WA7). No extra `start` is needed: the retry loop re-attempts by itself.
- **DST-5b landed failure:** when a failed `Terminal` append had landed (its entry is in the journal after the failure), the heal produces no second `Terminal` entry and the row equals the landed status; when it had not landed, the retry appends exactly one. The scenario's seed sweep exercises both outcomes (DST-6 and DST-2 hold in each).
- **DST-5 no infrastructure terminal:** no journaled or published status is derived from an injected append failure: with `journal-fsync-failure` active during a drive, no `Terminal` appears, no row appears, and the claim stays held, until the heal. A step with a `max_duration` budget that spans the injected fault is not exhausted by it (P8).
- **DST-6 one terminal entry:** the journal of the correlation never holds more than one `Terminal` entry, including with a second `start` raced against a first (the engine is driven through its port; the sim journal never yields, so on the paused runtime the second `start` is always a claim no-op; the stale-load interleaving of ADR-0405 is proven by the engine acceptance test named in § "Formal protocol model", not by DST-6).
- **Settling rule for these scenarios.** The oracles never await `WorkflowEngine::join_all` while an append fault is injected: the task waits in its retry by design and `join_all` would not return. They settle through the paused runtime (§ "Timeline semantics" rule 2), heal, advance the logical clock in bounded steps, and settle again.
- Existing expectations that change under P6 are listed in `distill/upstream-issues.md` U-18; DISTILL re-baselines them.
- Planner (feature-delta § "Planner behaviour" rules unchanged): a `fault-journal-fsync-failure` row is placed so it overlaps a drive; a `restart-engine` row follows at least one such fault in a fraction of schedules, so the failed-append-then-restart path is reachable from a seed, not only from a hand-written schedule.
- Quint validation: #33 and #35 stay "none" in § "Scenarios, declared classes and spec coverage"; ADR-0401 validates only scenarios on its Q1 list and this feature adds none.

## `[REF]` DISTILL obligations

Record, per scenario: contract, owner path, fault stimulus, oracle, tier. Test-local scenarios and fixtures are DISTILL's to shape; no production seam, flag or enum variant exists for a test.

1. **Replay and determinism.** For every timeline scenario over 32 seeds: running a seed twice on independent runtimes gives equal full digests (default lane, no cfg); a planned schedule written to a file, read back and replayed gives the same full and semantic digests. Process-scoped nondeterminism (address-space layout, hasher seeds, environment) needs a second process: the existing `crates/overdrive-sim/tests/integration/dst_seeded_reproduction.rs` (`integration-tests` lane, `host_pure`; rewritten in place) runs the `dst` binary (`CARGO_BIN_EXE_dst`) with `--validate-every 0 --seed S` twice as two processes and compares the per-scenario full digests read from the stdout result lines. Constraint (ruling 2026-12-09): every binary-driven test passes `--validate-every 0`, so no code reachable from a nextest-run test reaches the `quint` spawn and ADR-0402 holds; no test keeps a hardcoded list of non-spec scenarios. This covers the existing smoke tests (`dst_harness_smoke`, `dst_clean_clone_green`), which run every scenario without `--only` and take the flag instead of being narrowed. The binary nextest builds carries the cfg like every other build, so no build step, target-directory choice or nextest slow-timeout override applies.
2. **Sensitivity.** The gate is a pure function over per-seed semantic digests: synthetic sets give `insensitive` (one distinct digest over 32), ok (two), `not-evaluated` (fewer than 32). A synthetic scenario whose events do not depend on the seed but whose row offsets do yields one distinct semantic digest and fails the gate. Every real scenario shows at least 2 distinct semantic digests over 32 seeds and emits a final-state event.
3. **Twin comparison** is a pure function over two event lists: identical gives equal, a differing event gives the first diverging index and both events.
4. **Streams.** Two invariants never share a stream.
5. **Schedule file.** Write then read round-trips for every scenario's rows and every fault op (proptest, generators next to the types), including seeds above `i64::MAX`; an unknown `op`, an unknown key in a row or `[draws]`, a missing field, a non-decimal seed and an unknown invariant each fail with a parse error.
6. **Shrink.** The shrinker is a pure function over a schedule and a `FnMut(&Schedule) -> bool` oracle: with an oracle that fails only while two named rows are present it returns exactly those rows plus `heal`; `heal` is never removed; it terminates within rows × passes oracle calls. The Quint-rejection oracle is a pure function over (replay result, verdict): a `spec_trace` that is not `Some(Ok(_))` is not a failure.
7. **Corpus.** The default-lane corpus test replays every entry; a stale entry fails the test.
8. **Heal and liveness.** For the cluster scenario: after `heal_all` and a drain, convergence holds; with the `heal` row removed from a schedule that holds a persistent partition, the liveness check fails (the check has teeth). One scenario only. **The gossip faults bite:** over 32 seeds, the cluster scenario's trace shows at least one withheld delivery for `gossip-loss` and at least one delivery whose order differs from enqueue order for `gossip-reorder` (trace events the scenario emits for withheld and reordered deliveries); a planner that places loss or reorder rows with nothing pending fails this.
9. **Sim hook contracts.** Per gossip hook: effect during the fault, effect at `heal_all`, the no-op cases, identical behaviour when unused. Per new clearing hook: it restores pre-injection behaviour. A wall-clock step-back followed by the scenario's liveness holds. The planner's `FaultClass` match is exhaustive, with no wildcard.
10. **Exit status.** Exit status is a pure function of a synthetic sweep outcome (pass gives 0, each failure kind gives 1), asserted in the `dst` binary's own test module.
11. **Moved checks.** Per ADR-0393: each deletion cites the named existing coverage; each added test fails when its property is violated (litmus); vacuous checks without coverage are returned as proposals.
12. **Summary and artifacts.** The summary writer over a synthetic outcome keeps the consumer-parsed fields on green and red runs and carries the added fields; artifacts land under `target/dst/`.
13. **Quint.** (a) The module renderer is a pure function over a synthetic `SpecRun`: at most 20 runs per chunk (`trace_1`…`trace_20`), the relative import path, the import of the binding's `trace` module with no restated instance, anchored run names, state-only steps as bare `expect`, the argument rendering. (b) The verdict mapper is a pure function over recorded real `quint test` outputs (pass; assertion rejection; typecheck error; a missing run name). (c) The derivation: `SpecRun::derive` over synthetic `SpecStep`s is a pure function per `#[spec]` form (an action with args, a `select`, `budget`, the `ordinal` and `budget` bounds); `GatewayRows` has a case per row of its table and each unclassifiable shape of § "Gateway derivation: `GatewayRows`", the restart window with its own cases (rows and closes absorbed, the numbering continuing with the same owner id staged again under a new gid). (d) The planners of the four scenarios with a spec stay within the spec's bounds and guards over many seeds (proptest), no fresh plan is `Some(Err(NotValidated))`, and the pure on-spec decision is false exactly for schedules holding an attack row or an unmapped fault row. (e) The compile-fail fixtures of § "What the derives reject", including the `select`-path fixtures and the multi-line-wrapper fixture, and the `owner_import` fixture (M15). (f) The canary and probe (spec-agnostic) are exercised by the startup probe on every run, not by a test. No test spawns `quint`: the real tool's accept-and-reject behaviour is shown by the startup probe on every run and by validation V-6.

14. **Workflow terminal publication** (ADR-0403, ADR-0404, ADR-0407): the oracle, driver and checks of § "Workflow terminal publication" (items DST-1 to DST-6 and the conformance driver, eight named runs), the `SimJournalStore` both-outcome and load-fails-while-armed hook contract test, and obligation R-1 (real redb over a failing storage backend, ADR-0406, ADR-0407), with a DISTILL note: re-verify the #5, #30 and #31 oracles against landed appends (landing is off for them) and against `load_journal` failing while the fault is armed; the engine change is DELIVER's, its RED proof is #33 and #35 failing before it.

Evidence tier: Tier 1 throughout (in-process, paused runtime, default lane), plus the one cross-process test in the `integration-tests` lane; Quint validation runs inside the `dst` binary where the toolchain is provisioned. No Tier 3 obligation of its own; `S-VOL-T3-04` is the existing pairing for the claim arbiter.

## `[REF]` Stale-documentation fixes (D12)

Inventory in `design/wave-decisions.md` D12; each fix lands in the slice that makes the claim true or false.

## `[REF]` Handoff

- Paradigm: object-oriented. `dst-lint` does not scan `overdrive-sim`; determinism is enforced by the twin check, the sensitivity gate and the compile-time `tokio_unstable` guard in the `dst` binary. `cargo xtask placement-lint` covers new tests. No new xtask subcommand.
- Dependencies introduced: `rand_chacha`, `sha2` (MIT/Apache-2.0; workspace dependencies if absent); tokio `test-util` in `overdrive-sim`; the workspace member `overdrive-sim-macros` (ADR-0422; `syn`, `quote`, `proc-macro2` are existing workspace dependencies, `trybuild` the existing pinned one); the Quint toolchain at the pinned minimum for the CI `dst` job and the nightly job. Removed: `turmoil`.
- External tool: `quint` (Apache-2.0), probed at startup (ADR-0402). Contract tests for external services: none (no network service).
- DELIVER notes (ruling 2026-12-09, from DISTILL U-6):
  - **#28 and #29 world.** They compose `exit_observer::spawn` and hold a concrete `SimDriver` handle (today they hold `Arc<dyn Driver>`), which the `script_*` driver classes need.
  - **#24 world.** `make_tick` reads `Instant::now()` (a real clock); it takes the logical clock. Its tick-shape budget of 2 ticks grows by the number of scripted update failures.
  - **Volume recording double.** `RecordingVmm::create` (`inv/volume_launch.rs:128-148`) calls `hold_claim` before `inner.create` and never releases it on `Err`; with `fault-vmm-create-failure` it leaves a held claim with no process and #46 would report a false violation. Release the claim on `Err` before arming the class. This is a rig defect: production is unaffected (a failed spawn closes the fd).
  - **`clear_update_service_failures`.** `SimDataplane::clear_update_service_failures` has no DISTILL scaffold or hook-contract test yet (ruling 2026-12-09); the acceptance designer adds both beside the other clearing-hook tests.
  - **Workflow terminal stability (rulings 2026-12-11 and 2026-12-17).** ADR-0403 and ADR-0404 promise it; #33 and #35 assert it (§ "Workflow terminal publication"). Until DELIVER changes `workflow_runtime`, those two oracles fail, by design: that failure is the defect, now owned by this feature.
  - GH #413's workflow-engine spec checkbox is partly addressed by `specs/quint/workflow-terminal/` (terminal publication only; the engine's journal and re-drive protocol stay unmodelled). The issue is not edited here.
- DEVOPS wiring (platform-architect): no lefthook step (`lefthook.yml` unchanged); the CI `dst` job runs the bounded sweep (`--seeds 32`) and the nightly `schedule:` job runs the long sweep and the full corpus replay and uploads `target/dst/` (ADR-0400); `nightly.yml` header corrected; `bpf-build` stays a prerequisite. The workspace-wide `.cargo/config.toml` rustflags entry (ADR-0391) invalidates every CI cache key once; no per-job build tree, runner entry or `infra/metal/bootstrap.sh` change.

## Wave: DISTILL

> Specification: `distill/test-scenarios.md`. Classification: `distill/red-classification.md`. Findings for the design owner: `distill/upstream-issues.md`. Executable tests are Rust in `crates/overdrive-sim` and `crates/overdrive-control-plane`, plus destination tests in `overdrive-core`; there are no `.feature` files. Wave-decision reconciliation: DISCUSS absent, DEVOPS absent (warning), DESIGN's `wave-decisions.md` internally consistent: 0 contradictions. Project policy: no `docs/architecture/atdd-infrastructure-policy.md` exists; `.claude/rules/testing.md` is the infrastructure policy and decides every mechanism below (`Sim*` adapters at driven ports, real production owners, real `dst` binary as the driving port).

### [REF] Inherited commitments

| Origin | Commitment | DDR | Impact |
|--------|------------|-----|--------|
| DESIGN#DISTILL-obligations | the DISTILL obligations, Tier 1 in-process plus one cross-process test; tests never spawn Quint or the `overdrive` binary | n/a | every obligation has a named test or a named reason it is covered another way (`test-scenarios.md`) |
| DESIGN#ADR-0402 | no code reachable from a nextest-run test reaches the `quint` spawn | n/a | every binary-driven test that is not narrowed to a non-spec scenario passes `--validate-every 0`; Quint behaviour is tested through recorded real outputs |
| DESIGN#ADR-0393 | static checks leave DST; real content without an equivalent gets a default-lane destination test; vacuous checks without coverage are deleted outright | n/a | destination tests (GREEN on arrival); vacuous checks deleted with no test |
| DESIGN#R6 | each scenario receives every fault class that can affect its property, with an owner-promised oracle | n/a | per-scenario promise table in `test-scenarios.md` section 8; unpromised cells were dropped |
| DESIGN#ADR-0403 to ADR-0407 | a reported workflow terminal never changes; a retryable journal failure is retried in place and never reaches the body; `start` claims before it loads; the redb adapter reopens lazily; a retried append is idempotent by journal length | n/a | tests across the control-plane engine, the redb adapter, `SimJournalStore`, the DST oracle and the Quint driver (`test-scenarios.md` section 10); those that assert the new behaviour are RED-real until DELIVER changes the engine |

### [REF] Scenario list

Tests are named by the promise they state (`test-scenarios.md`); there are no scenario numbers to cite. Tags: `walking_skeleton` (the `cargo dst --seed 42` test), `driving_port` (every `dst_cli` test), `error` and edge (the malformed-schedule table, unknown scenario, unreadable replay, deterministic journal failures, the retry error paths), `property` (schedule round trip, LWW merge, shrink), `kpi` none (no KPI contract file for this feature).

Placement by area (classes in `red-classification.md`):

| Crate / lane | Placement |
|---|---|
| `overdrive-sim` default, in-module unit (`trace.rs`, `shrink.rs`, `bin/quint/{mapping,render,verdict}.rs`) | `overdrive_test_default!(host_pure)` already in force |
| `overdrive-sim` default, `tests/acceptance/dst_*.rs` and the re-baselined workflow tests | `placement!(host_pure)` per module |
| `overdrive-sim` default, `SimJournalStore` contract tests, `tests/sim_dataplane_service_endpoint_ownership.rs` | `overdrive_test_default!(host_pure)` / module placement |
| `overdrive-sim`, `integration-tests`, `tests/integration/{dst_cli,dst_seeded_reproduction,dst_harness_smoke,dst_clean_clone_green}.rs` | the binary's `overdrive_test_default!(host_pure)` |
| `overdrive-core` default | existing `host_pure` default |
| `overdrive-control-plane` default (`tests/acceptance/workflow_*`) | `placement!(host_pure)` per module |
| `overdrive-control-plane`, `integration-tests` (`bulk_load`, `quint_terminal`, `redb_recovery_tests`) | `placement!(host_pure)` |

Subtractive pass (design.md "No unrequested scope"): tests that restate a language or tooling guarantee, duplicate another test's contract, exercise a test helper's own branches, or pin crate-private helpers were removed or merged; the reimplemented digest formula was replaced by a pinned golden digest; internal structure is left to the crafter.

Test placement precedent: ADR-0005 (`tests/acceptance/*.rs`), `.claude/rules/testing.md` § "Integration vs unit gating" and § "Test placement" (every body is `host_pure`: no node-global kernel state, no `serve`, no guest). Nothing is `native_launcher` or guest-placed.

### [REF] WS strategy

One walking skeleton: `dst --seed 42 --only <scenario>` through the real binary over the real harness. Architecture of Reference: driving port real (the binary), driven internal real (owners such as `WorkflowEngine`, the redb journal adapter), driven external fakes (`Sim*` adapters, the injected clock, a `redb::StorageBackend` factory that injects storage faults). No per-feature Strategy A/B/C/D choice applies.

### [REF] Adapter coverage

| Adapter / hook (class) | Test(s) |
|---|---|
| `SimObservationCluster` partition/repair; `lose_pending`, `reorder_pending`, `stall`, `unstall`, `heal_all` (NEW) | `dst_sim_hooks` (lose, reorder, stall, plus the LWW merge proptest); existing `sim_observation_gossip_mechanics.rs` |
| `SimObservationStore` write/read failure hooks, `clear_alloc_status_rows_failures` (NEW) | scenario level through the heal-phase liveness baseline |
| `SimClock` fixed epoch; `step_wall_clock_back` | `two_sim_clocks_built_at_different_real_times_read_the_same_wall_clock`; `liveness_holds_after_a_wall_clock_step_back` |
| `SimDriver` stop/start/exit hooks | scenario level (#26 to #29) |
| `SimVmm` `inject_create_failure`, `clear_create_failure` (NEW), exit, kill | scenario level #44 to #46 |
| `SimJournalStore` (`JournalStoreError { Encode, Decode, Unusable, Io }`; armed `append` and `load_journal` return retryable `Io`; `with_landing(seed)` lands a failing append by a seeded draw; `probe` refuses while armed; `clear_fsync_failure` keeps landed entries) | contract tests in `src/adapters/journal.rs` (GREEN-guard); engine tests through a scripted double over it; `dst_workflow_terminal` through `with_landing` |
| `RedbJournalStore` (real adapter, `open_with` storage-backend factory) | `redb_recovery_tests.rs`: a failed call is `Io` and the next succeeds, a persistent fault then heal, a non-redb file is `Unusable` (faults at Write/SyncData on append and Read on load) |
| `SimViewStore` fsync failure | scenario level (#18) |
| `SimDataplane` update failure, `clear_update_service_failures` (NEW) | scenario level (#24); endpoint ownership destination tests |
| `SimVolumeBacking`, `SimVmHostState` (`clear_probe_fault`, `clear_scripted_failures` NEW), gateway doubles | scenario level (#39, #42 to #46) |
| `SimEntropy` (ChaCha8) | through draws and digests; no value pinned |
| `RootSeed`, `ScheduleFile`, `TraceDigest`, trace digests | `dst_schedule`, `dst_replay`, the pinned golden digest |
| Quint tool (external, probed) | verdict, probe and mapping tests on recorded outputs; never spawned by a test (the `workflow-terminal` quint-connect driver is the allowed conformance mechanism) |

### [REF] Driving adapter coverage

The `dst` binary (`cargo dst`): `--seed`, `--seeds`, `--replay`, `--only`, `--validate-every` have a subprocess test (walking skeleton, sweep, `--budget` rejected as an unknown flag, replay of an unreadable file, unknown scenario, `--validate-every 0`); `--jobs` and `--twin-every` are clap pass-through with no test of their own. Exit 0 (walking skeleton, sweep), exit 1 (unreadable replay; the other kinds through `exit_status`), exit 2 (unknown scenario); `summary.json` consumer and added fields; `output.log` mirror; first stdout line `seed: S` / `sweep root seed: R`. Not covered by a subprocess test, by design: any run that reaches the `quint` spawn, and the failure kinds `invariant`, `twin-mismatch`, `insensitive`.

### [REF] Scaffolds

Production scaffolds, exact public shapes from this document (bodies panic with `RED scaffold: ... is not implemented`): `RootSeed` (`sweep_seed`, `Display`, `FromStr`), `Harness::plan`, `Harness::replay`, `ScheduleFile::{read, write}` and `ScheduleFileError`, `TraceDigest` Display/FromStr, the `SpecTrace` type tree, `InvariantResult::{trace_digest, semantic_digest, spec_trace}`, `FaultClass::as_str`, `SimObservationCluster::{lose_pending, reorder_pending, stall, unstall, heal_all}`, `SimObservationStore::clear_alloc_status_rows_failures`, `SimVmm::clear_create_failure`, `SimVmHostState::{clear_probe_fault, clear_scripted_failures}`, `SimDataplane::clear_update_service_failures`. ADR-0404 to ADR-0407 scaffolds: `WorkflowEngine::request_shutdown(&self)` (panics), `RedbJournalStore::open_with` (`pub(crate)`, panics), `WorkflowCtxError::Halted` and `WorkflowDriveError::Halted` (variants with no producer; the engine's `Halted` arm panics with a RED scaffold message), `JournalStoreError::Unusable { message }` added with no producer and `JournalStoreError::FsyncFailed` removed (replaced by the retryable `Io`), `SimJournalStore::with_landing(journal_landing_seed)` (real, not a scaffold). Crate-private shapes chosen by DISTILL: `trace.rs`, `shrink.rs`, `bin/quint/*` (the crafter owns their structure). Not scaffolded, single cut left to DELIVER: `Harness::run(RootSeed)`, `RunReport.seed`, `SimObservationStore::single_peer(node_id)` and the builder seed removal, the `.cargo/config.toml` and `Cargo.toml` build entries, the `compile_error!` guard, the removal of `turmoil`, the catalogue move, the retrying journal cursor (its constructor inputs are the pinned `JournalRetryEnv`). Scaffold marker: the `SCAFFOLD: true` line and the `RED scaffold` panic text; detect with `rg -n "RED scaffold" crates/`.

### [REF] Pre-requisites

DESIGN driving ports: the `dst` binary, `Harness::{plan, run, replay}`, `WorkflowEngine::{start, request_shutdown}`. DEVOPS environment: none authored. Execution: the native metal host (`cargo xtask metal run -- cargo nextest run -p <crate> --features integration-tests`, `substrate=native`); no guest kit is needed for any new test (six existing guest-placed `overdrive-sim` tests fail there for want of `cargo xtask guest-kit-prepare`; environmental). One new workspace dependency, `rand_chacha 0.3` (for the pinned `ChaCha8Rng` in `SimJournalStore`), awaits the user's acknowledgement (`upstream-issues.md`). Fixtures: `crates/overdrive-sim/tests/fixtures/quint/` (recorded `quint test` outputs).

### [REF] Mandate-12 measurements (informational)

Rust, no Gherkin and no step decorators: criteria (1) to (3) are replaced by the project rules (typed domain values in the pinned surface, tests invoke the driving port or the owning module's function, no logic in a shared helper beyond file editing in `dst_support.rs` and the fault doubles in `workflow_publication_support.rs`); the step-reuse ratio does not apply.

### [REF] ADR-0403 to ADR-0407 coverage and tier

Obligation 14 and the ADR-0404 to ADR-0407 promises, by owner path:

- **Publication (P1 to P4), retry in place, shutdown, P8, claim-then-load, idempotent retry** at `WorkflowEngine::start` over a scripted double on `SimJournalStore` (`workflow_terminal_publication`, `workflow_journal_append_retry`, `workflow_start_claims_before_loading`, `workflow_append_retry_is_idempotent`): retried in place for append and read failures, capped and jittered backoff, the rate-limited error event, deterministic errors terminal (`Failed { Explicit }`; an unusable `Terminal` append publishes nothing), shutdown ends waiting instances with no `Terminal`, the retry wait excluded from `max_duration` and from the retry budget, the claim taken before the load, idempotency by journal length including a retried confirming reload, and a healed instance finishing without a further `start`.
- **P7 composition-root ordering**: observed through the pinned `workflow_engine` shutdown-stage events (P7); one composition-root test asserts the stage-event order. Not yet authored (DISTILL).
- **Redb adapter, lazy reopen**: three `RedbJournalStore::open_with` tests, RED-scaffold.
- **`SimJournalStore` semantics**: GREEN-guard contract tests.
- **DST oracle** (`dst_workflow_terminal.rs`): three `Harness::plan` / `replay` tests, RED-scaffold, specifying the planned restart-after-fault and landing-seed schedules; DELIVER lifts the terminal-stability checks into the #33 and #35 evaluators.
- **Quint conformance** of `specs/quint/workflow-terminal/` (`wt_conf`): 8 named runs pinned with `#[quint_test]` and one randomized `#[quint_run]` (pinned seed and step bound); every action is a driving-port call on the real engine; three runs are GREEN, the rest pending. The `journal` variable is projected through `JournalStore::load_journal` with the fault lifted for the read; `row` and `live` through `workflow_terminal_rows` and `live_instances`.

Tier 1 (paused or logical-clock runtime, `Sim*` ports); the driver and the redb tests run in the `integration-tests` lane on metal.

### [REF] Open items for the design owner

See `distill/upstream-issues.md` (open gaps only). Needing a decision: the new `rand_chacha` workspace dependency needs the user's acknowledgement.

**Handoff: DELIVER's first step is to implement the conformance-lint exemption for the `dst` binary (ADR-0402; `crates/overdrive-sim/src/bin/quint/render.rs`), so `cargo xtask conformance-lint` is green before any other step lands.**
