# Evolution — fix-redb-stores-spawn-blocking (GH #399)

**Finalized:** 2026-12-17. **Feature slug:** `fix-redb-stores-spawn-blocking`.
**Issue:** GH #399 (closed). **Decision records:** none. No ADR is added or
amended; ADR-0035 §4 / §6 and ADR-0066 §4 pin only "fsync before `Ok`", which this
change preserves. **Waves run:** DESIGN → DELIVER → FINALIZE (a bug fix; no
DISCUSS or DISTILL).

---

## 1. Problem

`RedbViewStore` and `RedbJournalStore` (`overdrive-control-plane`) called
synchronous redb from inside `#[async_trait]` async fns. Every write uses
`Durability::Immediate`, so each call blocked a tokio worker through an fsync on
the multi-thread runtime (cf. cberner/redb#30). The code justified the direct call
with "commits are ~ms" and with `spawn_blocking` adding an `.await` that throws off
DST yield-counting tests. The second reason shapes production code around a test
double, which `development.md` § "Production code is not shaped by simulation"
forbids.

The path is production-reachable: `overdrive serve` composes both stores
unconditionally; every reconcile tick calls `write_through_bytes` and every
workflow step calls `append`. `overdrive-store-local` already wrapped its redb
calls in `spawn_blocking`.

## 2. What shipped

| Change | Commit(s) |
|---|---|
| `RedbViewStore`: `bulk_load_bytes`, `write_through_bytes`, `delete`, `probe` run in `spawn_blocking`, awaited before return | `a1ca54697` |
| `RedbJournalStore`: `append`, `load_journal`, `probe` run in `spawn_blocking` | `09ba74987` |
| Journal entries decode inside the blocking read, restoring the pre-change decode-vs-storage error precedence; join handling shared in one helper | `b25a1417b` |
| dst-lint rule `scan_source_async_redb`; `.claude/rules/rust.md` documents it and its known limits | `ca7d0e600` |
| Lint self-test covers `#[async_trait]` methods | `76847446d` |
| `overdrive-store-local` re-raises closure panics instead of reporting `Io` | `2c8031abc`, `2fb202385` |
| One shared `Rejoin` helper in `overdrive-store-local` for every join site | `16fc26ea0` |
| D4 recorded in the feature delta | `29100fbdc` |

The `ViewStore` / `JournalStore` traits and the error enums are unchanged. The
fsync-then-in-memory-insert ordering holds because the caller awaits the join
handle before the insert. The "synchronous redb call" comments and the
yield-counting rationale are deleted. `RedbViewStore::open` and
`Database::create` (boot, sync) are unchanged.

## 3. Decisions

| ID | Decision |
|---|---|
| D1 | Every runtime redb call moves into `tokio::task::spawn_blocking`, not `block_in_place` (which panics on `current_thread` runtimes). |
| D2 | `JoinError` contract: a panic re-raises with `resume_unwind(err.into_panic())`; a cancelled task is `unreachable!`. Tokio cancels a blocking task only when the pool shuts down before the closure starts, and by then the awaiting caller has been dropped. |
| D3 | `dst_lint::scan_source_async_redb` flags a zero-argument `begin_write()` / `begin_read()` in async context in `adapter-host` `src/`. A sync closure handed to `spawn_blocking` is the escape; there is no marker. Known limits are named once, in `rust.md`. |
| D4 | `overdrive-store-local` follows D2. Behaviour change: a closure panic used to surface as a retryable `Io` error and now unwinds the awaiting task. |

**Rejected alternatives (D2).** A typed `BlockingTaskCancelled` variant on each
error enum defends a state no caller can observe; it was dropped after design
review. Folding the `JoinError` into `Io` misclassifies a panic as a disk error and
lets the resync pass retry a deterministic panic forever.

**Cancellation.** After this change a caller can be dropped at the join-handle
await while the closure still runs to completion and commits. In production this
happens only at engine or runtime teardown; the next boot's `bulk_load` /
`load_journal` sees the committed row (ADR-0035 §4, ADR-0066 §4).

## 4. Delivery

Three DES-monitored steps (01-01 view store, 01-02 journal store, 01-03 lint), then
the D4 follow-up delivered outside the roadmap. Step 01-02 and 01-03 each took one
revision pass (`b25a1417b`, `76847446d`) logged as behaviour-restoring or
coverage-only (RED not applicable).

## 5. Review

- **Design review** led to dropping the `BlockingTaskCancelled` variant.
- **Slice reviews** caught `load_journal` decoding on the blocking worker, which
  changed error precedence and copied the buffer twice. Fixed in `b25a1417b`.
- **Five-lens round** (adversarial, subtractive, bug-hunter, security, performance)
  found no blockers. Fixes: one shared helper in place of two, a stale comment, and
  the D4 record.

## 6. Known and accepted (user decision, no action)

- After `kill_for_test`, an in-flight blocking closure may keep a redb file open for
  a few milliseconds, so a same-directory reopen could return
  `DatabaseAlreadyOpen`. Test-only; not reproduced in 80 runs.
- View and journal writes now share tokio's blocking pool with intent-store writes,
  so an operator-API write flood could delay reconciler writes. Unmeasured.

## 7. Documentation

Website docs and blog post waived by the user for this fix. No verification
expectations were authored: the change is internal threading with no
operator-observable surface.

## 8. Evidence pointers

- Feature workspace (kept as delivery history): `docs/feature/fix-redb-stores-spawn-blocking/`
  — `feature-delta.md` (D1–D4), `deliver/roadmap.json`, `deliver/execution-log.json`.
- Not migrated: no design, ADR, scenario or UX artifacts exist for this feature.
- Lint self-test: `xtask/tests/dst_lint_async_redb_self_test.rs`. Rule text:
  `.claude/rules/rust.md` § "Concurrency & async".
- Issue: GH #399, with the delivery summary comment.
