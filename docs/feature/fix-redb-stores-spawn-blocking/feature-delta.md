# Feature delta — fix-redb-stores-spawn-blocking (GH #399)

## Wave: DESIGN / [REF] Problem

`RedbViewStore` (`crates/overdrive-control-plane/src/view_store/redb.rs`:
`bulk_load_bytes`, `write_through_bytes`, `delete`, `probe`) and
`RedbJournalStore` (`crates/overdrive-control-plane/src/journal/redb.rs`:
`append`, `load_journal`, `probe`) call synchronous redb inside `#[async_trait]`
async fns. Every write uses `Durability::Immediate`, so each call blocks a tokio
worker through an fsync (the stores run on the multi-thread runtime). The
in-code justifications are "commits are ~ms" and "`spawn_blocking` adds an
`.await` that throws off DST yield-counting tests". The second is a production
shape bent to a test double, which `development.md` § "Production code is not
shaped by simulation" forbids. `overdrive-store-local` (`redb_backend.rs`,
`observation_backend.rs`) already wraps every redb call in `spawn_blocking`.

Neither ADR-0035 (§4 durability, §6 `WriteThroughOrdering`) nor ADR-0066 (§4)
pins a direct, non-`spawn_blocking` call. They pin only "fsync before return
`Ok`", which this change preserves. No ADR is needed and none is amended.

Reachability (`development.md` § "Ground the premise"): `overdrive serve` composes
both stores unconditionally (`node_adapters.rs` `open`); every reconcile tick calls
`write_through_bytes` and every workflow step calls `append` on the production path.

## Wave: DESIGN / [REF] User decisions (approved 2026-12-08)

- **D1 — approved by the user, 2026-12-08.** Every runtime redb call in both stores
  moves into `tokio::task::spawn_blocking` (not `block_in_place`). The ADR-0035 §4
  and ADR-0066 §4 ordering holds: the caller awaits the join handle, so the commit
  and fsync are complete before `Ok` returns and before the runtime's in-memory
  insert. The justification comments are deleted. `RedbViewStore::open` and
  `Database::create` (boot, sync fns) are unchanged.
- **D2 — approved 2026-12-08 under the user's "whichever is correct" delegation.**
  Panic re-raised, cancellation unreachable, no new error variants. See "Interface
  contract".
- **D3 — approved by the user, 2026-12-08.** `dst_lint` gains a rule flagging a
  blocking redb transaction inside async context in `adapter-host` crates. See
  "Lint rule contract".
- **D4 — approved by the user, 2026-12-08, as a follow-up after the three roadmap
  steps; delivered outside the DES roadmap in commit `2c8031abc`.**
  `overdrive-store-local` follows D2. Every `spawn_blocking` join site in
  `redb_backend.rs` and `observation_backend.rs` uses a private `Rejoin` helper
  (`crates/overdrive-store-local/src/blocking.rs`) in place of the former
  `map_join_error` / `map_to_io` fold. Behaviour change: a closure panic previously
  surfaced as an `Io` error the caller could retry; it now unwinds the awaiting task,
  as a direct call would. Rationale is D2's: a panic is a bug, not an I/O failure, and
  retrying a deterministic panic loops. No error variant is added or removed;
  `IntentStoreError::Io` and `ObservationStoreError::Io` remain for real I/O failures.

## Wave: DESIGN / [REF] Interface contract

Trait signatures (`ViewStore`, `JournalStore`) and the error enums
(`ViewStoreError`, `JournalStoreError`, `ProbeError`) are unchanged: no new
variant, constructor or `#[from]`.

### D2 — `JoinError` contract

Awaiting a `spawn_blocking` handle yields a `JoinError` in two cases:

1. **The closure panicked** (`is_panic()`). **Contract: re-raise it** with
   `std::panic::resume_unwind(err.into_panic())`, preserving the payload and the
   pre-change behaviour (the awaiting task panics, exactly as with a direct call).
   It is not an I/O condition, and a recoverable error would let the resync pass
   retry a deterministic panic forever. This re-raises a panic that already
   occurred; it is not a new panic.
2. **The task was cancelled** (`!is_panic()`). **Contract: `unreachable!` with a
   message stating the invariant**: a blocking task is cancelled only when the
   blocking pool shuts down before the closure starts, and by then the awaiting
   caller task has already been dropped. Basis (tokio 1.52.3,
   `runtime/blocking/pool.rs:396-400, 164-166, 566`): a started closure always runs
   to completion; the stores never call `abort()`; on `Runtime` drop the scheduler's
   tasks (including the caller awaiting the handle) are dropped before the blocking
   pool shuts down. No store caller can observe the cancelled `JoinError`
   (rust.md § "Logically unreachable `None` / `Err`"; design.md § "Correct, and no
   more than correct").

Alternatives evaluated: a typed `BlockingTaskCancelled` variant on each enum
(rejected: defends a state no caller can observe); folding the `JoinError` into `Io`
(rejected: misclassifies a panic as a disk error); re-raise-plus-`unreachable!` as
above (chosen).

The probe runs as ONE `spawn_blocking` closure returning `Result<(), ProbeError>` with
its three legs and `ProbeError` variants unchanged. The join→result conversion may be
one private helper in `overdrive-control-plane` shared by both stores; that is internal
structure and the crafter's call.

Doc updates in the same steps: the `redb.rs` module headers lose the direct-call
rationale; the trait-method `# Errors` text is unchanged.

**store-local (D4).** `overdrive-store-local` applies the same contract through its
private `Rejoin` helper: panic → `resume_unwind(into_panic())`, cancelled →
`unreachable!`. A follow-up (in progress) makes the control-plane stores and
store-local share one helper instead of two.

## Wave: DESIGN / [REF] Lint rule contract (D3)

New in `xtask/src/dst_lint.rs`; xtask gains no `overdrive-*` dependency.

- **Scope.** `adapter-host` crates, `src/` only — the same loop that runs
  `scan_source_async_fs` (`scan_workspace`), which now also calls the new scanner.
- **Detected shape.** A method call (`syn::ExprMethodCall`) whose method name is
  `begin_write` or `begin_read` with **zero arguments**, evaluated in async context:
  the closest enclosing fn is `async`, or an `async {}` block, or an `async` closure.
  Every redb access starts at one of these two calls and every blocking cost
  (`open_table`, `commit`, fsync) follows from the transaction they return, so
  flagging the root covers the chain without enumerating `commit` (too generic a
  name).
- **Exemptions (identical to the `std::fs` rule).** A sync closure resets the async
  context, so `spawn_blocking(move || db.begin_write()…)` is not flagged even though
  it sits lexically inside the async fn. Sync fns/methods are not flagged.
  `#[cfg(test)]` modules and fns are skipped. No escape-hatch marker: the sync
  closure and the sync helper are the escape, and a marker would only add a way to
  keep the defect.
- **Types.** New `BannedKind::BlockingRedbInAsync`; new `pub fn
  scan_source_async_redb(source, file) -> Result<Vec<Violation>>` beside
  `scan_source_async_fs`. `Violation.banned_path` is `.begin_write()` or
  `.begin_read()`; `replacement_trait` is `tokio::task::spawn_blocking`.
- **Diagnostic.** Header: `error: blocking redb transaction inside async fn
  (adapter-host crate)`. Help: `wrap the redb work in tokio::task::spawn_blocking and
  await the join handle — begin_write / begin_read / commit block the tokio executor
  (commit fsyncs)`. Reference line: `see .claude/rules/rust.md ("Concurrency & async")`.
- **Known limits (named in ONE home: the rust.md bullet; the scanner's rustdoc only
  points to it).** The scan is untyped: it matches the method name, so a non-redb
  type with a zero-argument `begin_write` or `begin_read` in an async fn would be
  flagged (none exists in the workspace). It misses a transaction handed into an
  async fn as a parameter, a sync helper (called from async) that opens a
  transaction, `Database::create` / `open` (once-per-boot, sync call sites), and
  trait default `async fn` bodies (not visited: no `visit_trait_item_fn`, the same
  gap as the `std::fs` rule).
- **Docs.** Extend the rust.md § Concurrency & async bullet "No blocking
  `std::fs::*` inside `async fn`" to cover redb transactions, naming
  `scan_source_async_redb` and the limits above. Timeless discipline only: no ADR,
  feature or status wording.
- **Existing diagnostic cite.** The `std::fs` diagnostic text at
  `xtask/src/dst_lint.rs` ~:4035 cites `.claude/rules/development.md` ("Concurrency &
  async"); the rule lives in `.claude/rules/rust.md` § Concurrency & async (verified).
  Step 01-03 changes that diagnostic text to cite rust.md.

## Wave: DESIGN / [REF] Lifecycle Gate Ownership

Not applicable — no lifecycle gate is added, removed or moved; the change alters the
thread a store call runs on, not any state's owner or meaning.

## Wave: DESIGN / [REF] Formal protocol model

Not applicable — no protocol changes: the fsync-then-in-memory-insert ordering
(ADR-0035 §6, ADR-0066 §4) is preserved because the caller awaits the join handle
before the insert.

## Wave: DESIGN / [REF] Cancellation note (dropped caller)

Before this change the store async bodies contained no `.await`, so a caller could
not be dropped mid-call. After it, a caller can be dropped at the join-handle await,
and the closure still runs to completion and commits (a started blocking task is not
cancelled).

Production drop points are teardown only:

- **Workflow `append`.** `WorkflowEngine` holds its tasks in a `JoinSet`
  (`crates/overdrive-control-plane/src/workflow_runtime/mod.rs` :209, created :285) and
  never calls `.abort()` on it, so an instance task is dropped only at
  engine/runtime teardown. The instance's `ClaimSet` slot (`live_instances` :229,
  claimed via `try_claim` :413) lives in process memory and dies with the process, so
  no same-process resume can read the journal before the in-flight append commits.
  The next boot's `load_journal` sees the committed step and replays it (ADR-0066 §4).
- **Reconciler `write_through_bytes`.** `ReconcilerRuntime::persist_view`
  (`reconciler_runtime.rs` :727) is dropped only at runtime teardown (that file has no
  `.abort()` and no `select!`). The row is durable and the in-memory map was not
  updated, which is the state ADR-0035 §4 already covers for a crash between fsync
  and insert (step 7 → 8). The next boot's `bulk_load` reads the persisted view, and
  `reconcile` is level-triggered.

This follows superseded in-flight work running to its bound (reconcilers.md); no
cancellation path is added.

## Wave: DESIGN / [REF] Test obligations

- Existing store tests stay and must pass unchanged in behaviour: the `redb.rs` unit
  tests in both stores, `redb_view_store.rs`, `redb_view_store_no_leak.rs`,
  `workflow_journal/journal_writes_to_redb.rs`, `workflow_e2e/*`, and the
  `reconciler_runtime` unit tests.
- Paused-time check: tests that use tokio paused time (`start_paused` /
  `time::pause`) and drive these redb stores must still pass, since blocking work runs
  under paused-time auto-advance. A search found no paused-time test that names
  `RedbViewStore` / `RedbJournalStore`; the paused-time tests in
  `crates/overdrive-control-plane/src/quint_quiescence.rs`,
  `shared_network_recovery_acceptance.rs` and `src/guest_network/**` reference
  `ViewStore` / `run_server` / `node_adapters`. The crafter runs them and reports
  whether any reaches a Redb store.
- JoinError contract: one unit test in the `#[cfg(test)]` module of each `redb.rs`
  (or of the shared helper) driving the conversion with the `Err` of a joined
  `spawn_blocking` closure that panics with a marker string: the panic is re-raised
  with that payload (`#[should_panic(expected = …)]`). The cancelled arm is
  `unreachable!` and carries no test. No production test seam is added.
- Lint: `xtask/tests/dst_lint_async_redb_self_test.rs`, mirroring
  `dst_lint_async_fs_self_test.rs` (`integration-tests`, `overdrive_test_default!(host_pure)`):
  flagged — `begin_write` and `begin_read` in a free async fn, an impl async method,
  an `async move` block, and an `#[async_trait]` impl method; not flagged — a sync
  fn, a sync closure passed to `spawn_blocking` inside an async fn, a `#[cfg(test)]`
  mod, a `#[cfg(test)]` fn, and a bare `.commit()` (the single deliberate
  non-detection case, documenting the root-only limit).
- Tree gate: `cargo xtask dst-lint` is green on the tree after steps 01-01 and 01-02.
  If it flags a site outside the two stores, the crafter surfaces it as a blocker;
  it does not add an exemption.
