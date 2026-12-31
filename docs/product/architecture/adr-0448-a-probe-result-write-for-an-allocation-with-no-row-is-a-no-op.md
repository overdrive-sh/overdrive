# ADR-0448: A probe-result write for an allocation with no row is a no-op

## Status

Proposed (DESIGN of `terminal-alloc-retirement`, GH #320, decision D11). Not accepted until the user approves it. Split out of ADR-0415 by design review round 1 (one ADR, one decision).

## Context

`write_probe_result` writes the probe table without reading the allocation's row (`probe_runner/mod.rs`, `observation_backend.rs`). `supervised_probe_loop` races only its sleep against the cancel token; a tick that won the race runs `probe_tick` to completion, bounded by the probe's `timeout_seconds` (default 5 s, ADR-0057), and then writes. `stop_alloc` runs after the terminal row is durable and cancels no running tick. Probe tasks start strictly after the allocation's `Running` row (`on_alloc_running`), so a probe write for an allocation with no `alloc_status` row is never a legitimate write. On `overdrive workload delete` of a Service whose guest has stopped answering, a tick begun while the allocation ran can still be inside its prober call when the stop finishes. The delete path retires the row in the next evaluation (ADR-0419), seconds before the tick's deadline; the tick then writes a probe row for an allocation with no row. Nothing retires it: the workload is `Deleted`, no reconciler evaluates it, and `retire_allocations` skips an id with no `alloc_status` row (ADR-0415). It is a permanent leak and breaks "a `Deleted` workload holds no rows". Reachable by code, not observed: 0 late probe rows in 54 real stops against a guest that answered at once, kernel 7.0.0-48; no wedged prober was constructed, so the rate is unmeasured (`spike/findings-p2-late-writers.md`).

## Decision

`write_probe_result` for an allocation that holds no `alloc_status` row returns `Ok(())` with no mutation and no event, the shape of a last-write-wins loser, decided in the same transaction as the write. A probe write for an allocation that holds a row is unchanged. The contract is in `docs/feature/terminal-alloc-retirement/feature-delta.md` section 3.1a.

## Alternatives considered

- **Make the probe runner await its in-flight tick before `stop_alloc` returns, so no tick can write after the terminal row.** Violates `reconcilers.md` "Superseded in-flight work runs to its bound; it is not interrupted" (the result of superseded work is discarded, not awaited) and delays the terminal row and the deletion by up to the probe timeout on every stop.
- **Sweep probe rows of an allocation that has no row from a later evaluation (a stage or the resync pass).** Violates G-3 on the delete path: the late row appears after `Deleted`, when no reconciler evaluates the workload again, and the sweep would also need a new read surface that lists probe rows without an allocation row.
- **Make the probe runner stop before the terminal row is written.** Violates atomicity: cancellation cannot interrupt a tick already past its check, so a row can still land; the discard must be decided where the write is decided.
- **Do nothing: a late probe row is inert.** Violates "a `Deleted` workload holds no rows" and leaks a row per such delete.

## Consequences

Positive: a late probe write cannot leave a row; no persisted state. Negative: `write_probe_result` pays one `alloc_status` point read inside its existing write transaction, per probe tick per allocation, no extra fsync; a probe write for a never-written allocation is silently dropped (no caller depends on it: probe tasks start after `Running`).

Links: `docs/feature/terminal-alloc-retirement/feature-delta.md` sections 3.1a, 9 (V-2); ADR-0415, ADR-0419; `spike/findings-p2-late-writers.md`.
