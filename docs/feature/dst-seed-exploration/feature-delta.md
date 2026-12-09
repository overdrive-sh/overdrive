# Feature-Delta — dst-seed-exploration (DESIGN)

> Interface contracts only: the public and cross-crate surface of `overdrive-sim`, persisted and wire formats, CLI surface, invariants. Private structure is the crafter's. Decisions: ADRs 0380–0392. Rulings and validation items: `design/wave-decisions.md`.

## `[REF]` Scope and shape of the change

`crates/overdrive-sim` (`crate_class = "adapter-sim"`) is the only crate whose public surface changes, plus deletions from its catalogue and new default-lane tests in the crates that own moved checks. No production crate changes behaviour. The `dst` binary stays the one entry point behind `cargo dst`.

Contract shapes (design principle 12), non-obvious rows:

| Component | Shape | Universe / mechanism |
|---|---|---|
| Schedule planning | pure function | `Harness::plan(RootSeed, Invariant) -> ScheduleFile`; no I/O, no clock |
| Schedule execution | bounded-change | mutates only the scenario's own world and trace sink; no filesystem write |
| Failure-file, summary and Quint-module writers | bounded-change | write only under `$CARGO_TARGET_DIR/dst/` |
| `--replay` | unbounded-preservation of the file | reads the file; on its own failure writes the normal failure artifacts |
| Quint spawn | bounded-change | spawns `quint test` over modules under `target/dst/quint/`; only in the `dst` binary target |

## `[REF]` Seed streams and run-time draws (ADR-0382)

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

## `[REF]` Timeline driver and scenario semantics (ADR-0380)

```rust
impl Harness {
    pub const fn new() -> Self;
    pub const fn only(self, invariant: Invariant) -> Self;
    /// Pure. The schedule the seed plans for one scenario.
    pub fn plan(seed: RootSeed, invariant: Invariant) -> ScheduleFile;
    /// Plan and execute every selected scenario; one paused current_thread runtime for the call.
    pub fn run(self, seed: RootSeed) -> Result<RunReport, HarnessError>;
    /// Execute one stored schedule (no planning). Never spawns Quint.
    pub fn replay(file: &ScheduleFile) -> Result<RunReport, HarnessError>;
}
```

`Harness::run` takes `RootSeed` (it took `u64`). The shared three-host build is removed; each scenario builds the world it needs.

Runtime: `Builder::new_current_thread().enable_time().start_paused(true)` (tokio feature `test-util` in `overdrive-sim`'s `[dependencies]`); `rng_seed(runtime_rng_seed)` in a line compiled only under `cfg(tokio_unstable)` (ADR-0381).

Timeline semantics:

1. A run executes a schedule: rows at logical offsets `at`, ordered by `(at, file order)`.
2. For each row the driver advances the paused tokio clock to `at`, ticks the world's `SimClock` by the same delta, **settles**, applies the row, **settles**, appends trace events, then runs the scenario's safety checks.
   - **Settle rule.** To settle is to run the runtime until no task can make progress, before the next advance or row. The primitive is `tokio::time::sleep(Duration::from_nanos(1)).await` in the driver's future on the `start_paused` `current_thread` runtime. tokio rounds the deadline up to its 1 ms timer granularity (`runtime/time/source.rs:19`), so each settle advances tokio virtual time by at least 1 ms. It is placed after each clock advance and after each row apply, so a timer arm is never ready together with an event arm. The paused clock auto-advances only when the scheduler parks with no runnable task, no deferred wake and no pending wake, so the sleep resolves only once the runtime is idle (tokio 1.52.1 `src/runtime/time/mod.rs:259-274`, `src/runtime/scheduler/current_thread/mod.rs:390,796-807`; full reading in `spike/findings-paused-runtime.md` § "Settle barrier"; measured in `spike/findings-settle.md`). The barrier covers in-runtime tasks (ready tasks, wake chains) and `spawn_blocking` (an in-flight blocking task inhibits auto-advance, `runtime/blocking/schedule.rs:25,47`); it does not cover OS threads or external I/O, so a scenario uses none (rule 5), and it does not run ahead to a tokio timer further out, so a scenario holds no tokio timer other than the settle. The settle makes the intended schedule deterministic; it does not replace `rng_seed` (§ "Build contract"). Consequence: a `SimClock` timer branch and a row-fed event branch of one `select!` are never ready at the same poll, so the unbiased `select!` sites the gateway scenarios reach (`overdrive-gateway/src/application.rs:512,1231,2125`, `overdrive-sim/src/adapters/gateway.rs:528,1602`) do not race. Validation item V-8 (done: control 95/100 twin mismatches without the settle between tick and event, 0/100 with it).
3. The fault phase ends at the `heal` row. The heal phase advances one scenario tick at a time up to the scenario's liveness bound and runs the liveness check after each tick.
4. A safety violation ends the scenario at once. `InvariantResult.tick` is the 0-based ordinal of the row at which it was observed; for a liveness failure it is the number of heal ticks consumed.
5. A scenario never reads wall-clock time, never sleeps on tokio time except through a paused-clock advance, and never binds a socket.

Every scenario provides a closed row type (workload rows, fault rows, `heal`), its declared fault classes, a pure workload planner, a fault-phase length, a liveness bound, `apply`, safety and liveness checks, and trace emission including the mandatory final-state event. A scenario with a spec also records a `SpecTrace`. This is the capability set, not an API.

### Build contract (ADR-0381)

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
- **Where it runs.** DST is Linux signal: `overdrive-sim` depends on `overdrive-control-plane` and so on `overdrive-dataplane`, whose `build.rs` is Linux-gated, and a macOS host build is a different configuration. The lefthook pre-push step goes through `infra/hooks/linux-run.sh cargo run -p overdrive-sim --bin dst -- …` (metal when `.env` sets `OVERDRIVE_METAL_TARGET`, else Lima), as every other pre-push Rust step does. CI runs the same on Linux. Bare `cargo dst` on a macOS host is not a gate signal, as with `cargo check`.
- The artifact directory is `$CARGO_TARGET_DIR/dst/`; the build uses the workspace's normal target directory and cache key.
- **Every build has the cfg, so every `Harness` run is seeded**: the default-lane tests, the cross-process test and the `dst` binary compile the same `rng_seed` line and run the same seeded runtime. The corpus test and the determinism tests (obligation 1) still hold because of the settle rule (§ "Timeline semantics" rule 2), which keeps every unbiased `select!` a scenario's world reaches from having two ready branches at one poll; the runtime seed fixes the remaining unbiased-`select!` poll order. The settle makes the intended schedule deterministic; the seed makes the rest reproducible; neither replaces the other (ADR-0381).

## `[REF]` Fault vocabulary, planning and heal (ADR-0384, ADR-0385)

### Classes (closed vocabulary; `FaultClass::as_str`)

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
| `dataplane-update-failure` | `SimDataplane::script_update_service_failure` | count | one-shot, self-clearing |
| `volume-backing-fault` | `SimVolumeBacking::fail_next_command`, `hold_claim`, `drain`, `pause_ensure_after_create`, `resume_ensure`, `node_reboot` | none | `drain`, `resume_ensure`; one-shots self-clear |
| `vm-host-fault` | `SimVmHostState::script_kill_scope_failure`, `script_discard_artifacts_failure`, `script_observe_failure` (FIFO queues, consumed one per call), `inject_probe_fault` (persistent) | error kind | NEW `clear_probe_fault`; NEW `clear_scripted_failures` |
| `gateway-fault` | `SimConnectHold::hold`/`release`, `SimGatewayConnectDataplane::fail_next` (a connect-probe failure), `fail_next_public_arm`, `fail_next_upstream_arm` | operation and error from closed sets | `release`; one-shots self-clear |

`SimVmm::clear_create_failure` empties the `create_fault` slot whichever `inject_*` form armed it; the class fires only the one-shot form, and the persistent confinement and persistent-create forms are not part of any class.

NEW clearing hooks (sim-only, public, `&self`, return nothing): `SimObservationStore::clear_alloc_status_rows_failures`, `SimVmm::clear_create_failure`, `SimVmHostState::clear_probe_fault`, `SimVmHostState::clear_scripted_failures` (empties the three queues). Each restores the adapter to its behaviour before the matching injection. They are covered by the user's ruling that persistent classes get sim-only clearing counterparts; their consumers are #26, #28, #29, #36 (read failures), #44 to #46 (create failure) and #39 (the two vm-host hooks).

`clock-wall-step-back`: `max_back` is declared per scenario and is smaller than every wall-clock duration the scenario's liveness check depends on (an SVID validity, a retry `max_duration`), so the jump can reorder wall-clock-derived values but not expire what liveness needs. The liveness check runs on the logical clock and must hold after the jump.

### Scenarios, declared classes and spec coverage

**Rule.** A scenario declares every class that can affect its property: (a) its world holds the adapter the class's hooks mutate, or the extension adds it through a port the owner under test already takes; (b) the owner reacts to the fault in a way the property constrains; (c) for a scenario validated against a Quint spec, the fault has an action in the spec's alphabet, otherwise a schedule holding it is not validated (ADR-0391). A scenario that fires no hook of a declared class today is extended in this feature to receive it: its row enum gains the fault ops and its oracle states what the owner promises under the fault, citing the owner contract that promises it (an ADR or trait documentation). An oracle with no promise behind it is not written. Worlds that must gain an adapter: #24 replaces its fixture write-back with `SimDataplane` (which implements `ProgrammedServiceView`); #39 applies the reclamation plan through `SimVmHostState`; #42 and #43 add `SimGatewayConnectDataplane::fail_next`. Oracles, fixtures and per-scenario extensions are DISTILL's.

| # | Scenario | Declared classes | Validated spec |
|---|---|---|---|
| 4 | `sim-observation-lww-converges` | `gossip-partition`, `gossip-loss`, `gossip-reorder`, `gossip-stall` | none |
| 5 | `replay-equivalence-provision-record` | `journal-fsync-failure`, `observation-write-failure` | none |
| 18 | `write-through-ordering` | `view-store-fsync-failure` | none |
| 24 | `hydrator-eventually-converges` (carries `hydrator-idempotent-steady-state` as a post-convergence check) | `dataplane-update-failure` | none |
| 26 | `exit-event-observable-outcome` | `driver-exit`, `observation-write-failure`, `observation-read-failure`, `driver-start-rejection`, `clock-wall-step-back` | none |
| 27 | `terminal-contention-converges` | `driver-exit`, `driver-stop-failure`, `clock-wall-step-back` | none |
| 28 | `workload-gc-orphan-converges` | `driver-exit`, `driver-stop-failure`, `observation-read-failure`, `clock-wall-step-back` | none |
| 29 | `workload-gc-resubmit-creates-fresh` | `driver-exit`, `driver-stop-failure`, `driver-start-rejection`, `observation-read-failure`, `clock-wall-step-back` | none |
| 30 | `workflow-journal-write-ordering` | `journal-fsync-failure` | none |
| 31 | `workflow-exactly-once-effect-on-resume` | `journal-fsync-failure`, `observation-write-failure` | none |
| 33 | `workflow-budget-exhaustion-mints-terminal` | `journal-fsync-failure`, `observation-write-failure` | none |
| 35 | `workflow-per-step-retry-policy-governs-redrive` | `journal-fsync-failure`, `observation-write-failure`, `clock-wall-step-back` | none |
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
8. **Guards at apply time.** A planner cannot predict whether a timing-dependent guard will hold when a row fires (a launch whose predecessor still holds the lane). `apply` re-checks each guard against observed owner state. A row whose guard does not hold is still applied and the scenario's checks still run, but the run's `spec_trace` is `None`: the trace leaves validation and is never reported as a Quint rejection. A fresh plan whose trace is dropped is a planner defect (obligation 13d).
9. **Reclaim.** After a control-plane crash a live VMM is an orphan until the restart's reclamation ends it. The planner plans no launch row while it tracks an orphan; the effect is recorded as `OrphanReclaimed`.
10. **Gossip loss and reorder must act on something.** `lose_pending` and `reorder_pending` act only on deliveries pending at the call, and a delivery is pending only between a write and `at + gossip_delay`. The planner therefore places every `gossip-loss` and `gossip-reorder` row immediately after a write row on the same link at the same `at_ms` (file order: write, then fault), so the fault row fires inside the write's `gossip_delay` window. It tracks, per directed link, the writes planned since the link's last fault row, and draws `messages` (loss) and `window` (reorder) in `1..=pending` for that link; a link with no pending write gets no loss or reorder row (a `window` of 1 is a no-op and is never planned). Chosen loss or reorder rows that cannot be placed under this rule are dropped, and the class counts as unfired for the seed.
11. **`gossip_delay_ms` has a declared range.** The cluster scenario declares `GOSSIP_DELAY_MS` as an inclusive range (a lower bound large enough that two writes planned within one delay window exist, an upper bound below the fault phase length so deliveries land before the `heal` row); the planner draws `draws.gossip_delay_ms` uniformly from it in the `faults` stream. Offsets of workload writes are drawn so that, for a seed with a loss or reorder class chosen, at least one write pair falls on a link within one delay. The values are DISTILL's, reviewed with the scenario.

Liveness bound: each scenario declares its bound, in its own logical tick counted from the `heal` row, with the reason recorded in its documentation (what the owner needs, after heal, to reach the property). The bound is not stored in schedule files and is reviewed in DISTILL.

## `[REF]` Sim fault hooks (ADR-0385)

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

## `[REF]` Schedule file (ADR-0388; persisted)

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
}
/// Distinguishes an I/O failure from a parse failure; each carries the path.
pub struct ScheduleFileError { /* ... */ }
```

## `[REF]` Trace digests and the two sweep checks (ADR-0386)

```rust
pub struct TraceDigest([u8; 32]);     // Display / FromStr: 64 lowercase hex chars

pub struct InvariantResult {
    pub name: String, pub status: InvariantStatus, pub tick: u64, pub host: String, pub cause: Option<String>,
    pub trace_digest: TraceDigest,       // full digest
    pub semantic_digest: TraceDigest,    // scenario events + final-state event only
    pub spec_trace: Option<SpecTrace>,   // § Quint trace validation
}
pub struct Failure { pub invariant: String, pub tick: u64, pub host: String, pub cause: String }
pub struct RunReport { pub seed: RootSeed, pub invariants: Vec<InvariantResult>, pub wall_clock: Duration, pub failures: Vec<Failure> }
```

- **What a trace records.** Both digests record owner status and owner and driven-port effects only. They never record timer registration, arm poll order or any other scheduler-internal event. The traces are therefore twin-identical even on an unseeded runtime (V-8, measured on stable tokio: 0/100 mismatches on that trace; the strict trace that also logs `SimClock` sleep begin/drop order differed in 85 to 94/100, which is why it is not recorded). The runtime's `rng_seed` additionally fixes the poll order of unbiased `select!` arms; the settle does not substitute for it, and it does not substitute for the settle.
- Each event is a logical time, one label and a detail string. The detail is a deterministic function of scenario state: never a process id, path, OS-assigned port, wall-clock time, `Instant` or map-iteration-order text; ordered collections only. Events come from one scenario-global sink in global order across instances.
- **Full digest** = SHA-256 over every event, driver row-boundary events included: `at_ns_le8 ‖ len_le4 ‖ label ‖ len_le4 ‖ detail`.
- **Semantic digest** = SHA-256 over the scenario-emitted events only (no times, no driver events), in order, ending with the **final-state event**: the scenario's final world state rendered with ordered collections. Every scenario must emit it: a scenario that emits nothing makes the twin check vacuous (two empty traces always match).
- **Twin check:** plan and run a seed twice on independent runtimes and compare full digests. A mismatch prints the first diverging event (index and both events) and is failure kind `twin-mismatch`. No trace files are written.
- **Sensitivity:** per scenario, distinct semantic digests across fresh seeds (corpus replays excluded). Exactly 1 over at least 32 fresh seeds is failure kind `insensitive`; fewer than 32 is not evaluated.

`host` stays: the world's node name (`host-0` for single-node scenarios). The gateway scenario's practice of packing an FNV digest into `cause` ends.

## `[REF]` `cargo dst` command surface (ADR-0387)

```
cargo dst [--seed S | --seeds N | --budget DUR | --replay FILE] [--jobs J] [--only INVARIANT] [--twin-every N] [--validate-every N]
```

| Flag | Meaning |
|---|---|
| `--seed S` | One run with `RootSeed(S)` plus its twin check. No corpus replay, no sensitivity. Each result line carries the scenario's full digest. |
| `--seeds N` | Sweep: replay the corpus, then N fresh seeds derived from a fresh sweep root. |
| `--budget DUR` | Sweep: replay the corpus, then fresh seeds until DUR of wall time, validation included, is spent (`45s`, `2h`). In-flight seeds and Quint chunks finish; no new seed starts once the remaining budget no longer covers the validation of the traces already collected. The corpus always runs in full and is not subject to the budget. |
| `--replay FILE` | Replay one schedule file. Conflicts with `--seed`, `--seeds`, `--budget`, `--only`. |
| `--jobs J` | Parallel seeds (default: available parallelism). |
| `--only X` | Restrict scenarios and the corpus walk to one invariant. An unknown or deleted name is a usage error. |
| `--twin-every N` | Twin-check every Nth fresh seed (`index % N == 0`); default 1. |
| `--validate-every N` | Validate the Quint trace of every Nth fresh seed (`index % N == 0`); default 1. Corpus entries with a spec are always validated. |

`--seed`, `--seeds`, `--budget`, `--replay` are mutually exclusive. Bare `cargo dst` runs one fresh seed from OS entropy. `OVERDRIVE_DST_SEED` and `--nodes` do not exist.

First stdout line: `seed: <S>` for a single run; `sweep root seed: <R>` for a sweep. Every per-seed result line names its seed. Corpus replays run first and print `corpus: <path> ok|FAILED`.

Exit status: **0** every check passed; **1** any DST failure (an invariant on a fresh seed or corpus entry, a twin mismatch, an insensitive scenario, an unreadable corpus entry, a harness composition error, a Quint rejection, a Quint tool error, a refusal); **2** usage error (clap's own). The kind is in `summary.json`.

Failure block (stderr) keeps ADR-0006's shape (`dst: FAILED`, `seed`, `invariant`, `tick`, `host`, `cause`, `reproduce`) and adds `failure_file = target/dst/failures/<invariant>-<seed>.toml` when one was written. The `reproduce` line by kind: invariant, corpus, quint-rejected: `cargo dst --seed S --only <inv>` (a corpus failure: `cargo dst --replay <path>`); twin-mismatch: `cargo dst --seed S --only <inv>`, which runs the twin check; insensitive: `cargo dst --seeds 32 --only <inv>` (insensitivity is a property of the scenario and shows on any sweep of 32 or more seeds).

Per push: `cargo run -p overdrive-sim --bin dst -- --budget 45s --validate-every <N>` via `infra/hooks/linux-run.sh` (`cargo dst` is the same command through the alias); nightly: the same with `--budget 2h --jobs <all cores> --twin-every 16 --validate-every <N>` (values set by V-3).

### `summary.json` and artifacts

Directory `$CARGO_TARGET_DIR/dst/` (default `target/dst/`): `output.log`, `summary.json`, `failures/`, `quint/`. `summary.json` keeps every existing field (`.github/workflows/ci.yml` parses `.seed`, `.invariant`, `.tick`, `.host`, `.reproduce`, `.failing_invariant`, `.cause`) and adds:

| Field | Meaning |
|---|---|
| `sweep_root_seed` | sweep only |
| `seeds_run` | fresh seeds executed |
| `scenarios[].distinct_traces` | distinct semantic digests per scenario, sweep only |
| `failures[]` | `{kind, seed, invariant, reproduce, schedule}`; `kind ∈ invariant, corpus, twin-mismatch, insensitive, schedule-file, harness, quint-rejected, quint-error, refused`; `schedule` is the failure-file path when one was written |
| `quint` | `{version, traces_validated}`; absent when no validated scenario ran |

## `[REF]` Failure file, corpus and shrink (ADR-0388, ADR-0389)

- A failing seed writes `target/dst/failures/<invariant>-<seed>.toml` (schedule file form) after shrinking; `<seed>` is the decimal per-seed `RootSeed`. A twin mismatch or insensitive scenario writes no schedule file.
- Promotion is manual: copy to `crates/overdrive-sim/dst-corpus/<invariant>/<descriptive-name>.toml` in the fix commit. The directory holds only schedule files whose `<invariant>` is in `Invariant::ALL`.
- Corpus replay: every sweep runs the corpus first; `--replay` runs one entry; a default-lane nextest test in `overdrive-sim` walks `dst-corpus/**` and replays every entry through `Harness::replay` (`host_pure` placement). A passing entry is green; a failing one red; an entry that does not parse is exit 1 (`schedule-file`) or a failing test, never skipped. The nextest test checks each entry's own checks only and never validates a Quint trace.
- Shrink: given a failing schedule and an oracle (a function from a candidate schedule to "the same invariant still fails by any cause"), for each row in order try the schedule without it; keep the removal if the oracle says yes; repeat until a full pass removes nothing. `heal` rows are never removed. When the original failure is a Quint rejection, a candidate counts as still failing only if its replay yields a `spec_trace` (the schedule is plannable: every row on-spec and every guard held at apply) and Quint still rejects it; a candidate whose `spec_trace` is `None` is not a failure. The shrunk schedule is written; `seed` stays the original.
- Cost. Shrink runs only on failure, after the fresh-seed budget is spent; a Quint-rejection shrink costs at most rows × passes Quint invocations (one run each, 1.1 to 2.9 s measured). It is outside the per-push budget: a failing push is already failed.

## `[REF]` Quint trace validation (ADR-0391, ADR-0392)

### What the library records: `SpecTrace`

The library carries raw effects observed at the owner and its driven ports, and the state read through the owner's accessors. It names no Quint action and no spec path. The `dst` binary owns the mapping from effects to spec actions (reference: `spike/findings-quint-composed.md` § "Reference: effect to action mapping").

```rust
/// Some only when every row of the schedule has a spec action and every guard held at apply (§ Planner 8).
pub enum SpecTrace {
    NodeVolume(Vec<VolumeStep>),
    GatewayApplication(Vec<GatewayStep>),
}

/// One scenario step: the effects observed while it ran, in observation order, and the state read at its end.
pub struct VolumeStep { pub effects: Vec<VolumeEffect>, pub claim: ClaimRead }
/// `VolumeBacking::claim_state`: `Err(NotFound)`, `Ok(Free)`, `Ok(Held)`.
pub enum ClaimRead { NotFound, Free, Held }

/// `alloc` is the scenario-local allocation ordinal, 1-based, in mint order.
pub enum VolumeEffect {
    Declared,
    LaunchBegun { alloc: u32 },              // a `VmDriver::start` was spawned for the allocation
    EnsureCreated { alloc: u32 },            // the create call recorded at `SimVolumeBacking`
    EnsureActivated { alloc: u32 },          // the activate call recorded at `SimVolumeBacking`
    ClaimObserved { alloc: u32, claim: LaunchClaim }, // the launch's own `claim_state` read
    VmmCreateAccepted { alloc: u32 },        // `Vmm::create` result at the recording double
    VmmCreateRefused { alloc: u32 },
    GuestReady { alloc: u32 },
    StartReturned { alloc: u32, outcome: StartOutcome },
    VmmKilled { alloc: u32 },                // recorded by the step that invoked `exit_process`/`kill`
    ClaimDrained,                            // recorded by the step that invoked `drain`; none when already Free or a VMM is alive
    OrphanReclaimed { alloc: u32 },          // the restart's reclamation ended a VMM of an earlier allocation
    NodeRebooted,                            // one step: VMMs exited, pool rebooted, control plane restarted
    ControlPlaneRestarted,
}
pub enum LaunchClaim { Free, HeldLive, HeldDead }   // holder liveness read at the recording `Vmm` double
pub enum StartOutcome { Ok, HeldVolume, VolumeUnavailable, CommandFailed }

pub struct GatewayStep { pub effects: Vec<GatewayEffect>, pub status: ApplicationStatusRead }
/// `GatewayStatusReads::application_status()`, generation ids as the owner reports them, `draining` ascending.
pub struct ApplicationStatusRead { pub current: Option<u64>, pub draining: Vec<u64> }
pub enum GatewayEffect {
    RouteDeclared, RouteWithdrawn,
    ProbeReleased { token: u32 },            // the held connect probe was released and its result delivered
    ProbeFailed { token: u32 },              // `SimGatewayConnectDataplane::fail_next` failed it
    ConnectionOpened, ConnectionClosed { generation: u64 },
    GatewayRestarted,
}
```

Rules:

- An effect is an observation at the owner or its driven ports (a call recorded at `SimVolumeBacking`, a `Vmm::create` result, a `start` result), never the schedule row's intent. Fault hooks that do not log themselves (`exit_process`, `drain`, `node_reboot`) are recorded by the scenario's `apply` of the row that invoked them; the `heal` row records the effects of the clearing hooks it invokes.
- A step is the scenario's step; the state is read at its end, not after each effect (one step carries up to seven actions). A step with no observable effect (time passing) is not recorded.
- The projected state is read through the owner's accessors in § "Projection", never from the scenario's own bookkeeping.
- **When `spec_trace` is `Some`.** Every row of the schedule is on-spec and every guard held at apply. Per row op: a workload or fault op with a spec action produces steps; time-passing rows, `heal`, and rows that only arm a fault whose effect appears on a later row produce no step and do not disqualify; a row that deliberately violates a spec guard (the second launch while the first runs, the single-writer attack) and a fault with no spec action (`SimVmm::inject_create_failure`) disqualify, and the attack stays in the catalogue. The decision is a pure function of the rows and apply-time guards, not a stored flag: a shrunk schedule that loses a disqualifying row is validated again.
- An effect with no enabled spec action is a rejected trace. DELIVER confirms every mapping row against the spec's guards; a row that needs an action the spec lacks, or a guard it cannot satisfy, returns to DESIGN and is never mapped to a stutter.

### Projection

| Spec variable | Owner accessor | Source note |
|---|---|---|
| `node_volume`: `lv ∧ active` ⇔ claim ≠ `NotFound`; `claim ≠ 0` ⇔ `Held` | `VolumeBacking::claim_state(&WorkloadId)` (the mapping `quint_node_volume.rs` uses) | `SimVolumeBacking` is the named arbiter of the claim: the kernel's claim table is a driven-port fact the owner does not hold. Tier-3 pairing: `S-VOL-T3-04` (`crates/overdrive-host/tests/integration/volume_pool_backing.rs::claim_state_reports_held_free_and_not_found_as_the_kernel_does`, ignored until the guest-kit volume pool lands, as `quint_node_volume.rs` records beside its `sim-arbiter-ok` marker) |
| `gateway_application`: `st.current`, `st.draining` | `GatewayStatusReads::application_status()`, generations numbered by first appearance within the spec's `MAXG` | none: owner accessor |

Not compared for `node_volume`: `alloc`, `exhausted`, `booting`. `VmDriver::live_allocations()` lists an allocation in every supervision phase (`vm_driver.rs:2377`) and `Driver::status` returns `Running` for `Starting` and `Live` alike (`:2265`), so neither separates the spec's pending from running; after a VMM exit the entry stays until `release_supervision` (`exit_observer.rs:321`, `action_shim/mod.rs`), which this world does not compose; and failed-versus-terminated is the exit observer's row write. A projection built from the scenario's own `start` outcomes would compare the model with itself. The spec still advances those variables from the action sequence, so every guard is checked. The narrowing is tracked in GH #413.

### Generated module

- Written under `$CARGO_TARGET_DIR/dst/quint/<label>/chunk-<k>.qnt`; the spec is imported in place by a relative path computed from the module's directory (a pure function).
- One module per chunk, at most **10** runs per chunk and per `quint test` invocation (evaluation is superlinear in runs per module). Runs are named `trace_1`…`trace_10`, selected with an anchored match so the spec's own runs never execute.
- A run is `init.then(<action>).expect(<projected state> and Safety)…`; a state-only step is a bare `expect`. Only projected variables appear in an `expect`.
- Instance parameters are restated in the module (imports are not transitive): the parameters of the spec's conformance main (`vol_conf`: `OFF = Set()`, `REC = true`, `OPS` the full set, `LIMIT = 6`, `DVMAX = 2`; `app_conf`: `OFF = Set()`, `REC = true`), with, for `node_volume`, `NA = max(6, the largest number of launches in any trace of the chunk)` and `FB` = the largest number of fault-budget actions in any trace of the chunk. The fault-budget actions are the five that draw on the spec's `faults`: `VmmSigkill`, `DeviceSlow`, `LaunchCmdFail`, `CpCrash`, `NodeReboot` (`node_volume.qnt:44-46, 74`). The gateway spec's `MAXR = 3`, `MAXG = 4`, `MAXC = 2` are fixed, so its planner stays within them.
- A drift in the spec's constant list fails typecheck and is reported as `quint-error`, never skipped.
- A passing chunk's files are deleted; a rejected chunk's module and `quint` output are kept under `failures/` beside the failure file.

### Verdict mapping

A pure function from (exit status, output, expected run names) to one verdict per run: pass, rejected, or tool error (unparseable output, a run missing from the report, a typecheck failure). A rejected run is failure kind `quint-rejected` of the scenario: seed, shrunk schedule file, spec and run name in `cause`, retained module and output under `failures/`, exit 1. A tool error is `quint-error`, is not attributed to a seed and is not shrunk. Validation runs only on traces whose scenario checks passed.

### `quint` missing or unfit (ADR-0392)

When the invocation includes a validated scenario, before any seed runs the binary probes each spec involved: `quint --version` is at least the pinned minimum **0.32.0** (the version V-6 measured; raised deliberately), and one generated chunk holding an accept canary and a reject canary yields exactly those verdicts. The accept canary is a run over a prefix the spec accepts (`init` then one enabled action with its true projected state); the reject canary is the same run with one projected value flipped, which must be rejected as an assertion failure, not as a typecheck error. Any other outcome prints `dst: REFUSED quint: <reason>`, records kind `refused`, and exits 1. No validated scenario in the invocation: no probe, no requirement.

### Where it lives

The spawn, the spec paths, the effect-to-action mapping, the module renderer and the verdict parser are modules of the `dst` binary target only; the library exposes `SpecTrace` and nothing that names Quint, an action or a spec path. `cargo xtask conformance-lint`'s `quint-cli-oracle` and `spec-without-quint-connect` rules are changed in DELIVER to exempt the `dst` binary target's files; the same constructs elsewhere still fire.

### Cadence

Every corpus entry whose scenario has a spec is validated on every sweep and replay (the corpus runs in full whatever the budget). Fresh traces: every `--validate-every N`th seed. The values of N per push and nightly, and validation's share of the 45 s budget, are set after measuring the whole sweep (V-3); measured inputs are in `spike/findings-quint-composed.md`.

## `[REF]` Catalogue disposition (ADR-0383)

27 of 46 leave the catalogue; the 19 scenarios above stay.

### Leaving the catalogue (27)

Rule (ADR-0383): coverage that exists by name in the owning crate means deletion alone; real content with no equivalent gets its default-lane test in the same change; a vacuous or tautological check is deleted where real coverage exists by name and otherwise surfaced as a proposal; a per-event or steady-state property of an existing scenario folds into it (#25, #37, #38). Moves of #3, #6, #8, #9, #10, #12, #16, #17, #20, #21, #32, #34, #40 are deletion-only where the owning crate already has the test by name; DELIVER names it in the commit.

| # | Invariant | Disposition |
|---|---|---|
| 1 | `single-leader` | vacuous (true by construction): delete if real coverage exists by name, else proposal |
| 2 | `intent-never-crosses-into-observation` | vacuous (scans an empty snapshot): same; the trybuild coverage `testing.md` mandates is the candidate coverage by name |
| 3 | `snapshot-roundtrip-bit-identical` | `overdrive-store-local`: `testing.md` already mandates the snapshot-roundtrip proptest; delete if it exists by name, else add |
| 6 | `entropy-determinism-under-reseed` | `overdrive-sim` `SimEntropy` unit or proptest |
| 7 | `at-least-one-reconciler-registered` | vacuous (a constant): delete if covered by name in `overdrive-control-plane`, else proposal |
| 8 | `duplicate-evaluations-collapse` | `overdrive-core` `eval_broker` |
| 9 | `broker-drain-order-is-deterministic` | `overdrive-core` `eval_broker` |
| 10 | `reconciler-is-pure` | `overdrive-reconcilers` |
| 11 | `dispatch-routing-is-name-restricted` | vacuous (checks a loop the harness wrote): delete if the real dispatch is covered by name, else proposal |
| 12 | `intent-store-returns-caller-bytes` | `overdrive-store-local` |
| 13 | `job-scheduled-after-submission` | vacuous (empty inputs): delete if covered by name in `overdrive-reconcilers`, else proposal |
| 14 | `desired-replica-count-converges` | vacuous (empty inputs): same |
| 15 | `no-double-scheduling` | vacuous (empty inputs): same |
| 16 | `view-store-roundtrip-is-lossless` | `overdrive-control-plane` `view_store` proptest |
| 17 | `bulk-load-is-deterministic` | `overdrive-control-plane` `view_store` |
| 19 | `backend-set-swap-atomic` | tautological: delete if an existing `Dataplane` equivalence test covers it by name, else proposal; the property on `EbpfDataplane` stays at Tier 3 |
| 20 | `maglev-distribution-even` | `overdrive-core` `maglev` proptest |
| 21 | `maglev-deterministic` | `overdrive-core` `maglev` |
| 22 | `reverse-nat-lockstep` | fold into the existing `Dataplane` equivalence test if one covers `SimDataplane`; else proposal |
| 23 | `sanity-checks-fire-before-service-map` | vacuous (code under test is a local helper): Tier 2/3 own the real one; delete |
| 25 | `hydrator-idempotent-steady-state` | folded into #24 |
| 32 | `workflow-terminal-status-projection` | `overdrive-control-plane` `workflow_runtime` |
| 34 | `workflow-step-terminal-short-circuits` | `overdrive-control-plane` `workflow_runtime` (static: one run, one outcome, no schedule) |
| 37 | `supervised-vm-survives-every-tick` | folded into #39 as a per-event safety check |
| 38 | `vm-reclamation-idempotent-steady-state` | folded into #39 as its post-convergence check |
| 40 | `ending-in-flight-is-never-reclaimed` | `overdrive-reconcilers` `vm_reclamation` proptest |
| 41 | `service-backend-keys-are-disjoint` | fold into the same `Dataplane` equivalence test as #22 if present; else proposal; R-59 on `EbpfDataplane` stays at Tier 3 |

Mechanics per check, in one change: delete the `Invariant` variant, its `ALL` entry, `as_canonical` arm, `FromStr` arm, dispatch arm and evaluator; settle its coverage as above. `Invariant::from_str` then rejects the name. Moved tests are default-lane (`host_pure`); a moved test that needs `SimClock` for `overdrive-reconcilers` is an integration test under that crate's `tests/`.

## `[REF]` DISTILL obligations

Record, per scenario: contract, owner path, fault stimulus, oracle, tier. Test-local scenarios and fixtures are DISTILL's to shape; no production seam, flag or enum variant exists for a test.

1. **Replay and determinism.** For every timeline scenario over 32 seeds: running a seed twice on independent runtimes gives equal full digests (default lane, no cfg); a planned schedule written to a file, read back and replayed gives the same full and semantic digests. Process-scoped nondeterminism (address-space layout, hasher seeds, environment) needs a second process: the existing `crates/overdrive-sim/tests/integration/dst_seeded_reproduction.rs` (`integration-tests` lane, `host_pure`; rewritten in place) runs the `dst` binary (`CARGO_BIN_EXE_dst`) with `--only <non-spec invariant> --seed S` twice as two processes and compares the per-scenario full digests read from the stdout result lines. Constraint: it selects only scenarios with no Quint spec (`--only` over the non-spec set, never #42, #44 to #46), so no code reachable from a nextest-run test reaches the `quint` spawn and ADR-0392 holds. The binary nextest builds carries the cfg like every other build, so no build step, target-directory choice or nextest slow-timeout override applies.
2. **Sensitivity.** The gate is a pure function over per-seed semantic digests: synthetic sets give `insensitive` (one distinct digest over 32), ok (two), `not-evaluated` (fewer than 32). A synthetic scenario whose events do not depend on the seed but whose row offsets do yields one distinct semantic digest and fails the gate. Every real scenario shows at least 2 distinct semantic digests over 32 seeds and emits a final-state event.
3. **Twin comparison** is a pure function over two event lists: identical gives equal, a differing event gives the first diverging index and both events.
4. **Streams.** Two invariants never share a stream.
5. **Schedule file.** Write then read round-trips for every scenario's rows and every fault op (proptest, generators next to the types), including seeds above `i64::MAX`; an unknown `op`, an unknown key in a row or `[draws]`, a missing field, a non-decimal seed and an unknown invariant each fail with a parse error.
6. **Shrink.** The shrinker is a pure function over a schedule and a `FnMut(&Schedule) -> bool` oracle: with an oracle that fails only while two named rows are present it returns exactly those rows plus `heal`; `heal` is never removed; it terminates within rows × passes oracle calls. The Quint-rejection oracle is a pure function over (replay result, verdict): a `None` `spec_trace` is not a failure.
7. **Corpus.** The default-lane corpus test replays every entry; a stale entry fails the test.
8. **Heal and liveness.** For the cluster scenario: after `heal_all` and a drain, convergence holds; with the `heal` row removed from a schedule that holds a persistent partition, the liveness check fails (the check has teeth). One scenario only. **The gossip faults bite:** over 32 seeds, the cluster scenario's trace shows at least one withheld delivery for `gossip-loss` and at least one delivery whose order differs from enqueue order for `gossip-reorder` (trace events the scenario emits for withheld and reordered deliveries); a planner that places loss or reorder rows with nothing pending fails this.
9. **Sim hook contracts.** Per gossip hook: effect during the fault, effect at `heal_all`, the no-op cases, identical behaviour when unused. Per new clearing hook: it restores pre-injection behaviour. A wall-clock step-back followed by the scenario's liveness holds. The planner's `FaultClass` match is exhaustive, with no wildcard.
10. **Exit status.** Exit status is a pure function of a synthetic sweep outcome (pass gives 0, each failure kind gives 1), asserted in the `dst` binary's own test module.
11. **Moved checks.** Per ADR-0383: each deletion cites the named existing coverage; each added test fails when its property is violated (litmus); vacuous checks without coverage are returned as proposals.
12. **Summary and artifacts.** The summary writer over a synthetic outcome keeps the consumer-parsed fields on green and red runs and carries the added fields; artifacts land under `target/dst/`.
13. **Quint.** (a) The module renderer is a pure function over a synthetic `SpecTrace`: at most 10 runs per chunk, the relative import path, the restated instance, anchored run names, state-only steps as bare `expect`. (b) The verdict mapper is a pure function over recorded real `quint test` outputs (pass; assertion rejection; typecheck error; a missing run name). (c) The effect-to-action mapping is a pure function per mapping row over synthetic `SpecTrace`s; an unmapped effect is an error. (d) The planners of the four scenarios with a spec stay within the spec's bounds and guards over many seeds (proptest), no fresh plan yields a `None` `spec_trace`, and the pure on-spec decision is false exactly for schedules holding an attack row or an unmapped fault row. No test spawns `quint`: the real tool's accept-and-reject behaviour is shown by the startup probe on every run and by validation V-6.

Evidence tier: Tier 1 throughout (in-process, paused runtime, default lane), plus the one cross-process test in the `integration-tests` lane; Quint validation runs inside the `dst` binary where the toolchain is provisioned. No Tier 3 obligation of its own; `S-VOL-T3-04` is the existing pairing for the claim arbiter.

## `[REF]` Stale-documentation fixes (D12)

Inventory in `design/wave-decisions.md` D12; each fix lands in the slice that makes the claim true or false.

## `[REF]` Handoff

- Paradigm: object-oriented. `dst-lint` does not scan `overdrive-sim`; determinism is enforced by the twin check, the sensitivity gate and the compile-time `tokio_unstable` guard in the `dst` binary. `cargo xtask placement-lint` covers new tests. No new xtask subcommand.
- Dependencies introduced: `rand_chacha`, `sha2` (MIT/Apache-2.0; workspace dependencies if absent); tokio `test-util` in `overdrive-sim`; the Quint toolchain at the pinned minimum for the per-push step, the CI `dst` job and the nightly job. Removed: `turmoil`.
- External tool: `quint` (Apache-2.0), probed at startup (ADR-0392). Contract tests for external services: none (no network service).
- DEVOPS wiring (platform-architect): lefthook pre-push step and CI `dst` job run one command (ADR-0390); the nightly `schedule:` job uploads `target/dst/`; `nightly.yml` header corrected; `bpf-build` stays a prerequisite. The workspace-wide `.cargo/config.toml` rustflags entry (ADR-0381) invalidates every CI cache key once; no per-job build tree, runner entry or `infra/metal/bootstrap.sh` change.
