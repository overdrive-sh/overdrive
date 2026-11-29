# Findings — HTTP/1.1 upgrade transport and shutdown (V2, V3)

- Probe: `spike-scratch/operator-tunnel-upgrade/` (axum 0.7.9, axum-server 0.7.3, hyper 1.9.0, hyper-util 0.1.20, reqwest 0.12.28, rustls 0.23.39, tokio-rustls 0.26.4 — `Cargo.lock` versions). Server shape copied from `crates/overdrive-control-plane/src/lib.rs` (acceptor, tracked make-service, shutdown stage order).
- Metal run `002f546bbe6e963f29995c6c`, kernel `7.0.0-38-generic`. Log: `spike-scratch/operator-tunnel-upgrade/evidence/run-002f546bbe6e963f29995c6c.log` (collected with `cargo xtask metal collect`; the in-tree `evidence/` directory on the box was removed by a concurrent sync before it could be pulled).

## V2(a) — does a reqwest total timeout end an upgraded stream?

**Verdict: NO.** A 90 s idle-then-active upgraded stream survived with `timeout(30s)` set and without it. The prediction ("survives only without a total timeout") is falsified. Not measured: the timeout's effect on the request before `101`.

```
13:54:23.322 client[idle]: total-timeout(30s)=true idle=90s
13:54:23.324 client[idle]: response status=101 Switching Protocols version=HTTP/1.1
13:54:23.322 client[idle]: total-timeout(30s)=false idle=90s
13:54:23.324 client[idle]: response status=101 Switching Protocols version=HTTP/1.1
```

A reqwest client with default ALPN negotiates h2 and the upgrade fails:

```
13:54:23.364 client[h2default]: send error: ... hyper::Error(Http2, Error { kind: Reset(StreamId(1), PROTOCOL_ERROR, Library) })
```

## V2(b) — can the client tell why the server side ended?

**Verdict: NO (raw bytes cannot carry the cause).** Only an explicit server `shutdown()` gives a clean `Ok(0)`. A dropped task, a SIGKILL and a process exit all surface as `UnexpectedEof` without `close_notify`; a drop with unread client bytes in flight surfaces as `ConnectionReset`.

```
client[ev]: read +960ms -> Err kind=UnexpectedEof ... without sending TLS close_notify
client[ev]: read +961ms -> Err kind=ConnectionReset os=Some(104)
client[ev]: read +0ms -> Ok(0) = clean EOF (TLS close_notify then FIN)
client[halfclose]: read +904ms -> Ok(0) = clean EOF (TLS close_notify then FIN)
```

Client half-close works over the raw upgraded stream: the server reads EOF, keeps writing, and the client keeps reading.

## V3 — does graceful shutdown cover upgraded connections?

**Verdict: NO (hypothesis and prediction hold).** The tracker token drops at the upgrade hand-off (`conn_count` falls), so `connections.wait()` returns with a tunnel live. `graceful_shutdown(Some(5s))` did not end the tunnel: it stayed alive 25 s, 18 s past the deadline, and ended only when the probe process exited.

```
server: TRACKER TOKEN DROPPED conn#1
server: UPGRADE COMPLETE mode=echo conn_count=2
```

## Design implications

- **DD-2:** the tunnel client must be `http1_only()`. The handler should refuse a request that is not HTTP/1.1 with an upgrade available before it dials the guest.
- **DD-3:** framed `END{cause}` is required; the raw alternative would misclassify drop, kill and reset.
- **DD-8:** the tunnel supervisor must cancel and join sessions itself, before the existing shutdown stages; axum-server and the connection tracker do not cover upgraded sessions.

**Gate:** PROMOTE DD-2 (with the `http1_only` and HTTP/1.1-upgrade guard), DD-3, DD-8.
