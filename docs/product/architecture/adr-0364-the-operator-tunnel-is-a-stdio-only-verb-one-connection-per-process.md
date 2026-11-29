# ADR-0364 — The operator tunnel is a stdio-only verb: one connection per process

## Status

**Accepted** (2026-11-29, feature `operator-tcp-tunnel`, decision DD-1; approved by the user 2026-11-29). Interface contract: `docs/feature/operator-tcp-tunnel/feature-delta.md` § "Pinned interface contracts" C1.

## Context

An operator needs a private byte stream from their machine to a declared TCP listener of a Running VM Service, usable as an OpenSSH `ProxyCommand` (job J-OPS-006). Prior art splits: `fly proxy` and `kubectl port-forward` bind a local listener; `gcloud start-iap-tunnel --listen-on-stdin` and `cloudflared access ssh` offer stdio. OpenSSH starts one `ProxyCommand` process per ssh session and wants bytes on stdin/stdout.

## Decision

`overdrive tunnel <WORKLOAD> <PORT> [--alloc <ALLOC_ID>]` serves exactly one connection on stdin/stdout and exits when it ends. It binds no local socket. stdout carries only tunnel bytes; diagnostics go to stderr; only a session that completed cleanly exits 0.

## Alternatives considered

- **Stdio plus an optional `--listen` local-listener mode** (research recommendation). Serves non-ssh clients (a database GUI). Adds an accept loop, a bound local port, one upgrade per accepted connection and its own lifecycle and limits; the job and the issue's acceptance do not require it. Rejected for the first cut: agents propose, the user adds. The missing mode is a scope limitation tracked on #391.
- **Listener mode only** (`fly proxy` shape). Cannot be a `ProxyCommand` without a second process and `ssh -p`, and loses per-workload host-key naming. Rejected.

## Consequences

- Positive: no local state; nothing left behind when the process exits; smallest surface.
- Negative: a client that cannot spawn a `ProxyCommand` cannot use the tunnel until a listener mode exists.
- The `--alloc` pin is part of this decision; dropping it leaves deterministic selection only (ADR-0369).
