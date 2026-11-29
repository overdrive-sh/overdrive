# ADR-0365 — The tunnel is one HTTP/1.1 Upgrade, answered 101 only after the guest dial paired

## Status

**Accepted** (2026-11-29, feature `operator-tcp-tunnel`, decision DD-2; approved by the user 2026-11-29). Interface contract: feature-delta C2. Evidence: spike V2a (`docs/feature/operator-tcp-tunnel/spike/findings-upgrade.md`).

## Context

The operator surface is one axum `Router` served by `axum-server` 0.7.3 over rustls with ALPN `h2, http/1.1` (`crates/overdrive-control-plane/src/lib.rs`, `tls_bootstrap.rs`). `axum-server` serves connections with upgrades enabled, so `hyper::upgrade::on` works in a handler with no new crate. The CLI uses reqwest 0.12.28, whose `Response::upgrade()` yields an `AsyncRead + AsyncWrite` stream but which offers `h2` by default; `101` does not exist in HTTP/2 (RFC 9113 §8.6). The tunnel must not add a listening socket (D4).

## Decision

One tunnel is one `GET /v1/workloads/{id}/tunnel?port=&alloc=` request with `Connection: Upgrade` and `Upgrade: overdrive-tunnel/1`. The server completes selection, admission and the guest dial first; success is `101`, and every earlier refusal is an ordinary status with the existing typed `ErrorBody`. The CLI uses a dedicated `http1_only` client: with reqwest's default ALPN the connection negotiates h2 and the upgrade fails with `PROTOCOL_ERROR` (measured). The handler refuses a request that is not HTTP/1.1 with the upgrade token before it selects or dials, so a wrong client never opens a guest connection. A reqwest total timeout does not end an upgraded stream (measured: a 90 s idle-then-active stream survived a 30 s timeout), so the tunnel client sets none.

## Alternatives considered

- **HTTP/2 extended CONNECT (RFC 8441).** Would multiplex many tunnels over one TLS connection. Needs server `enable_connect_protocol`, and reqwest exposes no extended-CONNECT API, so a raw hyper h2 client is needed. The benefit only matters for a listener mode that is not in scope. Rejected.
- **WebSocket.** axum's `ws` feature is not enabled and the workspace has no client crate; it adds a framing layer neither end needs (ADR-0366 adds only the framing the tunnel needs). Rejected.
- **A second ALPN or raw TLS service on the same port.** `axum-server` owns the accept path; a second protocol bypasses the Router and its error mapping. Rejected.
- **`101` first, dial second** (simpler handler). Every dial failure becomes an in-stream condition the CLI must interpret, and the existing typed status mapping is lost. Rejected.

## Consequences

- Positive: no new dependency and no new listener; refusals reuse the typed error path; the OpenAPI document gains one route.
- Negative: one TLS connection per tunnel; the upgraded connection is outside hyper's request lifecycle, so its shutdown must be handled explicitly (ADR-0371): the connection tracker token drops at the upgrade hand-off and `graceful_shutdown` does not end the session (measured).
- The unauthenticated posture of the operator API is unchanged (user ruling, #81); the tunnel inherits it.
