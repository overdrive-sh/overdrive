# Research: Operator TCP tunnel from the Overdrive CLI to a declared listener of a running VM Service

**Date**: 2026-11-29 | **Researcher**: nw-researcher (Nova) | **Confidence**: High for codebase and kernel facts; Medium for prior-art details (single vendor page each); Low where marked [unverified] | **Sources**: 22 cited (11 external, 11 in-repo/vendored)

## Executive Summary

The tunnel is buildable on top of what exists, but three findings change the shape of the work.

1. **The operator API does not authenticate clients today.** The server's rustls config is built with `with_no_client_auth()` (`crates/overdrive-control-plane/src/tls_bootstrap.rs:537-538`); the CLI attaches a client certificate anyway and the CLI source states that the server "does not yet validate the client cert" (`crates/overdrive-cli/src/http_client.rs:9-12`). The issue's acceptance line "without a valid operator mTLS identity, the tunnel is refused" cannot be met until server-side client-certificate verification (#81) lands, or is delivered with this feature. This is the single biggest dependency.
2. **The HTTP stack can do an HTTP/1.1 Upgrade today with no new dependency, but the CLI client must be forced to HTTP/1.1.** The server negotiates `h2, http/1.1` (`tls_bootstrap.rs:543`) and serves through `axum-server` 0.7.3, which calls `serve_connection_with_upgrades` (`axum-server-0.7.3/src/server.rs:202`). The CLI's reqwest 0.12.28 has `Response::upgrade()` but will offer `h2` by default; `Upgrade`/101 does not exist in HTTP/2 (RFC 9113 §8.6), so the tunnel client needs `http1_only()`. Extended CONNECT over h2 needs a server opt-in (`enable_connect_protocol`) and a client reqwest does not expose.
3. **`GuestStream` cannot be handed to `tokio::io::copy_bidirectional`**, and has no split. It is a move-only object with `&mut self` async `read`/`write`/`shutdown_write` (`crates/overdrive-core/src/guest_transport/dial.rs:164-178`). The one existing relay (leg-S) uses a single-task `select!` on reads with inline writes (`crates/overdrive-dataplane/src/mtls/inbound.rs:167-181`), which can stall one direction while the other write is blocked. Whether that is acceptable for scp-sized transfers is a validation item; a duplex-safe bridge may need a new `GuestStream` surface, which is a DESIGN decision.

Recommended shape: `overdrive tunnel <workload> <port>` in stdio mode by default (the ProxyCommand case) with an optional `--listen` local-listener mode; one `GET /v1/workloads/:id/tunnel?port=N` HTTP/1.1 Upgrade per connection; the server dials first (so failures are real HTTP statuses), then sends 101; reuse `DialPurpose::Relay`; tunnel any declared TCP listener of a Running VM allocation (no new opt-in field; per-service authorization is #269); end the tunnel on Service stop, VM exit or `serve` shutdown by cooperative cancellation, with the operator told by the CLI based on how the stream ended.

## Research Methodology

**Search Strategy**: Read the issue JSON and existing project research; read the operator server (`overdrive-control-plane`), CLI client (`overdrive-cli`), ADR-0173 and `guest_transport` code directly; read pinned dependency sources in the local cargo registry (axum-server 0.7.3, hyper-util 0.1.20, hyper 1.9.0, reqwest 0.12.28, axum 0.7.9; versions from `Cargo.lock`); read kernel source from the `vendors/linux` submodule (v7.0); fetched vendor docs and RFCs for prior art and protocol facts.
**Source Selection**: Types: official docs, RFCs, kernel source, first-party code | Reputation: high (primary) | Verification: code claims cross-checked against ADR text; protocol claims against RFC text.
**Quality Standards**: 1 authoritative minimum for protocol and code facts, 2-3 for design-shaping claims where available. Analysis is labelled as such.
**Limitations**: (a) `docs/research/networking/ssh-and-raw-tcp-access-to-workloads-comprehensive-research.md`, named in the task, does not exist in this checkout (Glob found only the herdr research); the issue text summarises it ("class (e)"). It could not be extended; findings here stand alone. (b) Northflank and Teleport docs are on domains not in the trusted-source list, so they are not cited; `northflank ssh --proxyOnly` and `tsh proxy` are not analysed (Knowledge Gaps). (c) No shell tool was available: nothing was executed, so every runtime behaviour is source-reading, not measurement. (d) `vendors/cloud-hypervisor` was not needed.

## Findings

### Q1. Verb name and shape

**Prior art** (accessed 2026-11-29):

| Tool | Listener mode | Stdio mode | Notes |
|---|---|---|---|
| `fly proxy <local:remote> [host]` | Yes; binds `127.0.0.1` by default (`-b`); through WireGuard; picks "the first Machine address returned by an internal DNS query on the app", `-s` prompts to pick | No stdio mode; `--watch-stdin` terminates when stdin closes [1] | Listener only |
| `gcloud compute start-iap-tunnel INSTANCE PORT --local-host-port=` | Yes | Yes: `--listen-on-stdin`, shown in the PuTTY proxy command [2] | IAM role `roles/iap.tunnelResourceAccessor`, grantable per VM; firewall must allow IAP range; "not designed for bulk data transfers"; session cut after one hour idle [2] |
| `aws ssm start-session --document-name AWS-StartPortForwardingSession` | Yes (`localPortNumber`) | SSH through Session Manager is an `ssh` ProxyCommand-style integration; the page documents SSH requirements and that port forwarding/SSH sessions are not logged [3] | Requires agent on the node |
| `kubectl port-forward` | Yes (`127.0.0.1` and `::1`); `:PORT` auto-picks a local port | No | TCP only; RBAC verb `create` on `pods/portforward`; accepts pod, deployment or service name [4] |
| `cloudflared access ssh --hostname %h` | Page documents only the ProxyCommand form | Yes (ProxyCommand) | Launches browser auth first [5]. Listener form (`access tcp --url`) not on the fetched page |

**Analysis (interpretation)**: Every tool that targets SSH offers or documents a stdio form; the pure-listener tools (fly, kubectl) need the user to run a second process and point `ssh -p` at localhost, which loses host-key naming per workload. The issue's acceptance is stdio (`ProxyCommand overdrive tunnel <service> 22`). Listener mode costs one accept loop, and is what a non-SSH client (a database GUI) needs.

**Multiple connections**: stdio mode is one connection per process by construction (OpenSSH starts one ProxyCommand per `ssh`). In listener mode each accepted local connection should open its own upgrade request. No tool in the table multiplexes unrelated connections over one stream except kubectl (KEP-4006 describes a per-connection stream pair inside one upgraded connection [6]); that is a consequence of SPDY/WebSocket framing, not a requirement.

**Half-close**: fly proxy's `--watch-stdin` and the IAP stdio mode show the stdin-EOF-ends-the-tunnel pattern. The tunnel verb must instead map stdin EOF to a write half-close and keep reading until the far side ends (Q7), or `ssh`'s final bytes can be lost.

**Name**: `tunnel` is the issue's choice and is neutral (`port-forward` is the kubectl idiom for listener mode; `ssh` would imply the CLI manages keys and sessions, which it should not).

**Recommendation Q1**: `overdrive tunnel <workload> <port> [--alloc <id>] [--listen [ADDR:]PORT]`. Default is stdio (bytes on stdin go to the guest; guest bytes go to stdout; diagnostics only on stderr; nothing else on stdout). `--listen` is optional and may be left out of the first slice if the user wants the smallest cut (agents propose, the user adds). Config only from `~/.overdrive/config` per `crates/overdrive-cli/CLAUDE.md`.
**Confidence**: Medium-High (prior art is one page per vendor; the fit to the acceptance criteria is direct).

### Q2. Transport on the operator API

**What the server does today (code)**:
- One axum `Router` with `/v1/...` REST routes (`crates/overdrive-control-plane/src/lib.rs:5033-5044`); no tunnel/stream route.
- rustls `ServerConfig` with ALPN `h2` then `http/1.1` (`tls_bootstrap.rs:543`), served by `axum_server::from_tcp_rustls` (`lib.rs:5088`).
- Dependency versions (Cargo.lock): axum 0.7.9, axum-server 0.7.3, hyper 1.9.0, hyper-util 0.1.20, h2 0.4.13, reqwest 0.12.28, rustls 0.23.39, tokio 1.52.1. Workspace features: axum `http1,http2,json,tokio,query` (**no `ws`**) (`Cargo.toml:138`); reqwest `rustls-tls,json,http2` (`Cargo.toml:120`).

**Capability by option** (all read from pinned source):

| Option | Server today | Client today | Verdict |
|---|---|---|---|
| HTTP/1.1 Upgrade (101) with raw bytes after | `axum-server` 0.7.3 `server.rs:202` calls `builder.serve_connection_with_upgrades`, so `hyper::upgrade::on(request)` works in a handler; no axum feature needed. hyper-util's auto builder notes the upgrade path (`hyper-util-0.1.20/src/server/conn/auto/mod.rs:256`, `:907`) | reqwest 0.12.28 has `Response::upgrade()` returning an `Upgraded` that is `AsyncRead + AsyncWrite` (`reqwest-0.12.28/src/async_impl/upgrade.rs:67-75`). Client must be `http1_only()` (`async_impl/client.rs:1546`), else ALPN picks `h2`, where 101 does not exist: "HTTP/2 does not support the 101 (Switching Protocols) informational status code" (RFC 9113 §8.6 [7]) | Works with a dedicated CLI client; no new crates |
| HTTP/2 extended CONNECT (RFC 8441) | Needs `http_builder().http2().enable_connect_protocol()` (`axum-server-0.7.3/src/server.rs:128` exposes the builder; hyper-util `auto/mod.rs:1060`; hyper `server/conn/http2.rs:258`). Not enabled today. RFC 8441: client may send extended CONNECT only after the server advertises `SETTINGS_ENABLE_CONNECT_PROTOCOL=1`; `:protocol` names the protocol; END_STREAM = orderly close, RST_STREAM(CANCEL) = abrupt [8] | reqwest has no `ext::Protocol` / extended-CONNECT API (grep of `reqwest-0.12.28/src` returned 0 matches); a raw hyper h2 client would be needed | Needs server opt-in plus a new client stack; benefit is many tunnels per TLS connection |
| WebSocket | axum `ws` feature not enabled; axum 0.7.9's `WebSocketUpgrade` holds `hyper::upgrade::OnUpgrade` (`axum-0.7.9/src/extract/ws.rs:136`) and is an h1 upgrade | No WebSocket client crate in the workspace lock list searched | Adds a framing layer neither side needs |
| Raw ALPN / second TLS protocol on the same port | axum-server owns the accept path (`ShutdownAbortingAcceptor`, `lib.rs:3899-3928`); a second ALPN would bypass the Router | New transport | Rejected: largest change, no gain |

**Why kubectl moved to WebSockets (KEP-4006)**: SPDY "has been deprecated since 2015" and proxies/gateways stopped supporting it; the KEP notes HTTP/2 "does not support `Upgrade` requests" and that Go's library errors on an h2 request with an `Upgrade` header. The WebSocket protocol also gained a v5 stream CLOSE signal so a client can mark stdin finished, fixing a known half-close flaw [6]. Lesson: the reason to use a standard upgrade is intermediary compatibility; the half-close signal had to be added explicitly because the framing did not carry it. A raw-bytes upgrade over TLS carries half-close natively (TLS 1.3: close_notify closes only the sender's write side, "This does not have any effect on its read side" [9]).

**RFC 9110 CONNECT semantics worth knowing** [10]: after a 2xx the connection is in tunnel mode; a tunnel closes when an intermediary "detects that either side has closed its connection" and then must "close both connections". The RFC text does not describe half-close; Overdrive's endpoints are the two ends of the tunnel (no intermediary), so we define half-close ourselves (Q7).

**Hazards found in the CLI client**: `build_reqwest_client` (`crates/overdrive-cli/src/http_client.rs:500-513`) sets `.timeout(30s)` for the whole request and does not call `http1_only()`. A tunnel needs a second client builder with no total timeout (connect timeout kept) and HTTP/1.1 only. Whether reqwest's request timeout also ends an upgraded stream is [unverified]: the source was not traced; this is a validation item.

**Design consequence (analysis)**: because the server dials the guest before replying, errors known at admission (`NotServing`, `Capacity`, `Refused`, ...) can be returned as an ordinary HTTP status with the existing `ErrorBody`, before any upgrade. Only failures after 101 are in-band.

**Recommendation Q2**: HTTP/1.1 Upgrade with a platform-specific protocol token, on a new route (e.g. `GET /v1/workloads/:id/tunnel?port=N`), after the server completes the guest dial. h2 extended CONNECT is the upgrade path if one TLS connection per tunnel proves too costly for listener mode with many connections; it is not required by the acceptance criteria.
**Confidence**: High on capability (source-read at pinned versions; docs.rs hyper 1.9.0 `upgrade` module confirms `on()` for server and client [11]); Medium on the reqwest timeout behaviour.

### Q3. The ADR-0173 guest stream dial as a client surface

**Contract** (`crates/overdrive-core/src/guest_transport/dial.rs`):
- `trait GuestStreamDial` (`:54-62`): `async fn dial(&self, target: SocketAddrV4, purpose: DialPurpose) -> Result<GuestStream, GuestDialError>`. Required constructor argument of every consumer, never defaulted (`:24-26`).
- `enum DialPurpose { Relay, Probe }` (`:67-80`). It decides only whether the dial counts against the allocation's flow quota. `Relay`: "leg-S relaying a client connection. Takes a node flow slot and counts against the allocation's flow quota". `Probe`: takes a node slot, exempt from the allocation quota, bounded "by the probe count the allocation's spec declares (at most `GUEST_PROBE_SLOTS`)" = 8 (`guest_transport/mod.rs:560`).
- Quota: `GUEST_FLOW_MAX_PAIRS_PER_ALLOCATION = 4_096` (`guest_transport/mod.rs:553`); node capacity `GUEST_FLOW_MAX_PAIRS`. Enforced in the owner's dial: `quota_full` only when `purpose == Relay` (`crates/overdrive-control-plane/src/guest_network/dial.rs:79-96`), node capacity at `:97-104`.
- Admission order (`dial.rs:57-96` in the owner; contract at core `dial.rs:34-39`): resolve target IP to an Active lease with the port among its declared TCP listen ports, else `NotServing` (`:62-69`); quiesced -> `Quiesced`; control session not live -> `NoSession`; quota/capacity -> `Capacity`. Outcome errors: `Refused{errno}`, `TimedOut{errno}`, `PairingDeadline` (3 s, `wire.rs:813`; guest connect timeout 1.5 s, `wire.rs:808`), `Unreachable{errno}`.
- `GuestStream` (`:143-184`): move-only; `read`, `write`, `shutdown_write`, `end()`; `GuestStreamIo` is the trait object behind it (`:192-201`).

**Who constructs and consumes it**: `run_server` creates one `OwnerDial::unbound()` (`crates/overdrive-control-plane/src/lib.rs:3358`), binds it when the owner is composed at boot step 5, passes it to the probe runner (`lib.rs:3364-3370`, `probe_runner_boot.rs:62`) and to the mTLS enforcement factory for leg-S (`lib.rs:4393-4403`). leg-S calls `DialPurpose::Relay` (sim: `overdrive-sim/src/adapters/mtls_enforcement.rs:280`); the probe runner calls `DialPurpose::Probe` (`overdrive-worker/src/probe_runner/mod.rs:610,659`). No operator-API handler holds a `GuestStreamDial` today (grep of `guest_dial` in `lib.rs` shows only the boot wiring).

**What a tunnel needs**:
1. **Purpose**: `Relay`. The tunnel carries an operator's connection, unbounded in count, so the `Probe` exemption (designed for at most 8 dials per allocation) must not be borrowed. `Relay` shares the 4,096 per-allocation quota with mesh clients; the cost is that heavy mesh load can refuse an operator with `Capacity` and vice versa. A new `DialPurpose` variant (separate quota) is a contract change to a pinned enum and a decision for the user; the facts do not require it. [analysis]
2. **A handle on `AppState`**: the handler needs the `Arc<dyn GuestStreamDial>` (a new field on the state the Router closes over). This is composition-root wiring, not new trait surface.
3. **The target address**: `workload_addr` of the chosen allocation. `AllocStatusRow.workload_addr: Option<Ipv4Addr>` exists (`overdrive-core/src/traits/observation_store.rs:984`); the handler reads the observation store (Q5).
4. **A duplex bridge**: see Q7; `GuestStream` is not `AsyncRead/AsyncWrite`.
5. **Guest sees the gateway as the client** (ADR-0174: host-opened connections appear from the guest gateway), so sshd logs and `AllowUsers ...@host` rules see the guest gateway address, not the operator.

**Sim parity**: `SimGuestStreamDial` (`overdrive-sim/src/adapters/guest_stream_dial.rs:270`) and `SimSharedGuestNetworkOwner` already implement the trait, so the tunnel handler is DST-testable without new sim surface.

**Recommendation Q3**: new client of the existing port, `DialPurpose::Relay`, no new variant, no new quota. Surface "tunnels count against the same 4,096 per-allocation relay quota as mesh clients" to the user as a stated consequence.
**Confidence**: High (code and ADR agree).

### Q4. Which listeners can be tunnelled

- **Spec today**: `Listener { port: NonZeroU16, protocol: Proto }` only (`crates/overdrive-core/src/aggregate/workload_spec.rs:604-612`); a Service must declare at least one (herdr research §3.1). No `tunnel`/`expose` flag exists.
- **What the dial already enforces**: only a declared TCP listen port of an Active VM lease is dialable; anything else is `NotServing` (`guest_network/dial.rs:67-69`). So "any declared TCP listener" is the default behaviour of the port; an opt-in would be a new spec field plus projection into the owner's `listen_ports` (`guest_network.rs:86`, populated at `:608-621`).
- **Scope**: the dial exists only for VM workloads (ADR-0173 decision 2: exec/process workloads are dialled by plain TCP). The issue scopes to VM Services.
- **Prior art for opt-in**: GCP requires a firewall rule admitting IAP's range and an IAM role that can be scoped to one VM [2]; Kubernetes gates by RBAC verb `create pods/portforward` [4]; fly proxy has no per-port opt-in (any port reachable on the private network) [1]. In each case the gate is authorization on the caller, not a flag on the workload, except GCP's firewall.
- **Exposure analysis**: declaring a listener already makes the port a mesh backend and probe target; the tunnel adds an operator path that bypasses mesh mTLS policy and public routes. Per-identity/per-project control is #269 (out of scope per the issue).

**Recommendation Q4**: tunnel any declared TCP listener; add no spec field. If the user wants a workload-side opt-in, it is a scope addition that needs its own proposal (failure prevented: an operator tunnelling to a listener the owner meant to be mesh-only; cost: spec field, ADR, validation; cheaper alternative: #269 authorization). Record in the design that "any operator can tunnel to any declared TCP listener of any VM Service" is a limitation tracked by #269 (the issue already cites it).
**Confidence**: High on current behaviour; Medium on the recommendation (a policy choice).

### Q5. Allocation selection

- **Rows**: `AllocStatusRowV1` has `alloc_id`, `workload_id`, `node_id`, `state: AllocState {Pending, Running, Draining, Suspended, Terminated, Failed}` (`observation_store.rs:210-220`, `:919-930`) and `workload_addr: Option<Ipv4Addr>` (`:984`). `GET /v1/allocs` already reads these (`lib.rs:5038`).
- **Replicas**: `ServiceV1.replicas: NonZeroU32` (herdr research §3.1, `aggregate/mod.rs:358-367`); several Running rows can exist, and during replacement an old row may be Draining/Terminated while a new one is Pending/Running.
- **Prior art**: kubectl accepts deployment/service names and resolves to one pod; the task page does not state the selection rule [4]. fly proxy takes the first address from internal DNS and offers `--select` to choose a Machine [1].
- **Gap between observation and the dial gate**: the dial requires an Active lease (`CidPhase::Active`, `dial.rs:67`), which is the owner's state, not the `Running` observation. A row can be `Running` while the owner answers `NotServing` or `NoSession` (before activation, ADR-0173 decision 8), and `Running` does not mean sshd listens (`Refused`).
- **Stale-address hazard (important)**: the owner resolves the target by `workload_addr` alone (`guest_network/dial.rs:62-63`), not by allocation. If the handler reads a Running row, the allocation is replaced, and the address is leased to a different workload before the dial, the tunnel would reach the wrong VM. Whether leases are recycled that quickly was not established (`guest_network.rs:678` mentions a "Retiring lease" at the same offset; ADR text was not read in full). This is a risk to close in DESIGN, with options: dial-by-allocation (changes the pinned trait), or a re-check that the lease's allocation still equals the chosen one after the dial returns (needs an owner accessor that does not exist today).

**Recommendation Q5**: server-side selection among rows with `workload_id == id`, `state == Running`, `node_id == local`, `workload_addr` present; choose deterministically (e.g. highest `updated_at`, ties by `alloc_id`); optional `--alloc <id>` for the operator to pin. Zero eligible rows returns a typed error naming the states seen (no row, Pending, Failed...). Do not wait/retry inside the verb; ProxyCommand has no UI, so a clear exit is better than a hang. Resolve the stale-address hazard before accepting the design.
**Confidence**: Medium (selection policy is judgement; the code facts are High).

### Q6. Teardown

**Mechanisms on the VM side** (Linux v7.0 `vendors/linux`):
- VMM exit closes the vhost-vsock fd: `vhost_vsock_dev_release` (`drivers/vhost/vsock.c:753`) calls `vsock_for_each_connected_socket(..., vhost_vsock_reset_orphans)` (`:767-768`); the callback, for sockets whose peer CID no longer resolves (`:733`), sets `SOCK_DONE`, `peer_shutdown = SHUTDOWN_MASK`, `sk_err = ECONNRESET` and calls `sk_error_report` (`:746-750`). The host-side dial stream therefore sees a reset. (Matches ADR-0173: "a VMM exit resets the host vsock".)
- Guest RST: `VIRTIO_VSOCK_OP_RST` runs `virtio_transport_do_close(vsk, true)` (`net/vmw_vsock/virtio_transport_common.c:1463-1464`); a full shutdown with no data triggers a reset plus close (`:1448-1452`). ADR-0173 records that a plain `read()` sees EOF for a reset, so the owner classifies the end from its forwarder watch; the stream reports `Abort` vs `HalfClose` (core `dial.rs:206-214`).
- Owner-side: on allocation teardown, quiescence, session loss, "every pending and later `read`, `write` and `shutdown_write` returns `Err(ConnectionAborted)`" (`dial.rs:120-135`); dropping the stream closes the vsock, aborts the watch and releases the node slot and quota place (`:131-135`).

**Service stop**: stop -> allocation teardown -> owner aborts the stream (above). The tunnel's guest->client pump gets `ConnectionAborted`/`end() == Abort`. No tunnel-specific cleanup is needed in the guest-flow owner.

**`serve` restart**: `ServerHandle::shutdown` cancels the convergence loop and others, then `inner.graceful_shutdown(Some(drain_deadline))` and joins every accepted connection's tracker token (`lib.rs:3082-3137`). A hyper connection that has been upgraded no longer holds the request service; whether the connection future resolves at hand-off (releasing the tracker token) is not stated on the hyper 1.9.0 pages read ([12] says `poll_without_shutdown` is for the "done but not shut down" case, nothing on `with_upgrades`). The tunnel task must therefore hold its own `TaskTracker` token and a shutdown `CancellationToken`, and `shutdown` must cancel it before waiting; otherwise an upgraded tunnel could outlive the drain or be force-dropped. Cooperative token, not `abort()` (`.claude/rules/rust.md` "JoinHandle::abort() is never the shutdown mechanism"). The VM's fate on `serve` restart is owned by boot reclamation, not by the tunnel.

**How the HTTP stream ends and what the operator sees**: after 101 there is no out-of-band channel in a raw byte stream, so the end must be inferred by the CLI:
| Cause | Server action | CLI sees | CLI message |
|---|---|---|---|
| Guest half-close then FIN (sshd exits normally) | `shutdown` write half; close_notify then FIN | clean EOF after close_notify | none; exit 0 |
| Guest abort / VM exit / Service stop / owner abort | drop without graceful TLS close, or send close_notify after an explicit marker | EOF without close_notify, or reset (rustls reports a close without close_notify as a truncation risk, RFC 8446 §6.1 [9]) | "tunnel ended: the guest connection was reset" |
| `serve` restart | cancel token -> same abrupt end | same | "control plane connection lost" |
Because the CLI cannot distinguish the last two rows from each other with raw bytes, the alternative is a minimal framed protocol or a WebSocket close code carrying a reason (what KEP-4006 added a CLOSE signal for [6]). Trade-off for the user: raw bytes keep ssh/scp byte-exact with zero framing and the three outcomes above are enough for "a clear error"; framing gives reasons at the cost of a parser on both ends and a throughput/copy cost. Whether dropping a hyper `Upgraded` over TLS produces a distinguishable close_notify vs reset on the client is [unverified] and needs a spike.

**No state left behind**: the tunnel writes no intent, no observation row and no file; its only resources are the node flow slot and quota place (released at drop/abort, core `dial.rs:131-135`) and the HTTP connection. The CLI holds no state (no pidfile, no socket file in stdio mode; in listener mode only the bound local port).

**Recommendation Q6**: dial before 101; tunnel task owns a tracker token plus a shutdown token; end = half-close on guest half-close, abrupt close on any abort; the CLI classifies via close_notify presence and prints one stderr line. Offer the framed variant to the user as the alternative if per-cause messages are required.
**Confidence**: High on the kernel and owner mechanics; Medium on the HTTP-side behaviour (needs the spike).

### Q7. Byte-exactness, half-close, backpressure

**vsock half-close (kernel v7.0)**:
- `shutdown(SHUT_WR)` -> `vsock_shutdown` increments the mode so `SHUT_WR (1)` becomes `SEND_SHUTDOWN (2)` (`net/vmw_vsock/af_vsock.c:1184-1190`), sets `sk->sk_shutdown`, and calls `vsock_send_shutdown` (`:1214-1222`), which reaches `virtio_transport_shutdown` (`af_vsock.c:729` dispatches to `transport->shutdown`) sending `VIRTIO_VSOCK_OP_SHUTDOWN` with flag `VIRTIO_VSOCK_SHUTDOWN_SEND` (`virtio_transport_common.c:1084-1097`; value 2 at `include/uapi/linux/virtio_vsock.h:95`).
- The receiver sets `peer_shutdown |= SEND_SHUTDOWN` and fires `sk_state_change` (`virtio_transport_common.c:1443-1462`); only when both directions are shut does it finish closing (`:1448-1452`). So half-close is supported and the other direction keeps flowing. `GuestStream::shutdown_write` is documented to send "a vsock SHUTDOWN with flags 0x2" (`dial.rs:119`). ADR-0173 reports half-close matched TCP over 2,016 stress flows on Linux 7.0 (spike V-28).
- Credit-based flow control (`VIRTIO_VSOCK_OP_CREDIT_UPDATE`/`CREDIT_REQUEST`, `virtio_transport_common.c:1437-1442`) provides backpressure: a sender with no credit cannot enqueue, so a slow guest reader stalls the host writer.

**Across the bridge**:
- TLS: close_notify closes only the sender's write side (RFC 8446 §6.1: "This does not have any effect on its read side" [9]), so client stdin EOF -> `shutdown()` on the upgraded stream -> server reads EOF -> `GuestStream::shutdown_write()`; guest half-close (`end() == HalfClose`, read returns 0) -> server `shutdown` of the upgraded write half. This is exactly what `tokio::io::copy_bidirectional` does for two `AsyncRead+AsyncWrite` ends: "If an EOF is observed on one stream, shutdown() will be invoked on the other, and reading from that stream will stop"; completes when both directions have shut down; an I/O error returns immediately and unwritten data may be lost; two 8 KB buffers [13].
- **`GuestStream` does not fit `copy_bidirectional`** (not `AsyncRead/AsyncWrite`, methods take `&mut self`, no split, cancel-safe per contract `dial.rs:136-137`). The in-tree relay for the same type (`overdrive-dataplane/src/mtls/inbound.rs:106-181`) is a single-task `select!` over `tls.read` and `guest.read`, then an inline awaited write to the opposite side, with `shutdown_write()` on client EOF (`:185-195`). Consequence (analysis): while a write awaits, the other direction is not read; a full-duplex stall needs both a blocked write and the peer blocked writing back, which is rare for SSH (its channel windows bound in-flight data) but not impossible for a bulk `scp` in both directions plus a stalled guest. Not measured.
- Options for DESIGN: (a) reuse the leg-S shape (no new API; known limitation); (b) add a split/owned-halves surface to `GuestStream` (a contract change to a pinned type; surfaces as a decision, not for a crafter to invent); (c) adapt `GuestStream` into poll-based `AsyncRead/AsyncWrite` in tunnel-local code (private adapter; state machine over the two `&mut self` calls cannot run read and write concurrently either, so it has the same limitation unless the adapter owns two tasks and channels).
- Byte-exactness: guaranteed by TCP/TLS/vsock STREAM ordering (V-28: "Streams were byte-exact in both directions" [14]); the bridge must not buffer-and-drop on abort, and must flush before shutting down the write half.
- CLI side: stdout must carry only tunnel bytes; stdin EOF is a half-close, not "end the process"; do not use `fly proxy`'s `--watch-stdin` semantics.

**Recommendation Q7**: half-close mapped end-to-end (stdin EOF -> TLS write shutdown -> `shutdown_write`; guest `HalfClose` -> TLS write shutdown); bridge by the leg-S pattern for the first cut, with a DST/real-kernel duplex-stall test and a decision from the user on (b) if the test shows a stall.
**Confidence**: High on kernel half-close and tokio semantics; Medium on duplex-stall risk (analysis, not measured).

### Q8. Operator authentication

- **Client side**: the CLI loads the trust triple from `~/.overdrive/config`, pins the minted CA as the only root and attaches the client leaf as an identity (`overdrive-cli/src/http_client.rs:482-504`).
- **Server side**: `load_server_tls_config` ends in `.with_no_client_auth()` (`tls_bootstrap.rs:537-538`; doc comment at `:500-503`: "no client authentication (Phase 1 operator-auth via client cert lands later - see ADR-0010 Phase 2+)"). No handler reads a peer certificate or SPIFFE identity (grep of `peer_certificates`, `ConnectInfo`, `WebPkiClientVerifier`, `client_auth` in the control-plane `src` matched only that one line). ADR-0010 states Phase 5 mTLS and SPIFFE operator IDs are later work, and the CLI source repeats it.
- **Consequence**: today anyone who can open the TCP connection and trust the CA can call every `/v1` route; a tunnel route would inherit that. The acceptance "refused without a valid operator mTLS identity" requires server-side client verification with the operator CA as the client-cert root, which must precede or accompany the tunnel. The endpoint also defaults to a loopback bind (ADR-0010 context: `https://127.0.0.1:7001`), so reaching a remote node needs the operator config endpoint to name a reachable address; not investigated further.
- **What refusal looks like** (analysis from rustls behaviour, not fetched): with a required-client-cert verifier the handshake fails before HTTP and the CLI gets a TLS error; the CLI renders transport errors through `CliError::Transport` (`http_client.rs:17-18`). The exact alert and how reqwest surfaces it are [unverified].
- **Two CAs**: this is the operator/control-plane HTTPS CA (`mint_ephemeral_ca`, ephemeral per boot), not the workload-identity CA (CLAUDE.md "Two distinct certificate authorities"). Ephemeral per boot means an operator's certificate from before a `serve` restart is invalid after it, and the tunnel ends with the restart anyway (ADR-0010 line 109: recovering a lost client cert in Phase 1 is a restart of `serve`).

**Recommendation Q8**: treat server-side client-certificate verification (#81) as a blocking dependency and name it in the design; do not claim the acceptance line is met by the tunnel feature alone. If the user wants the tunnel to ship first, the limitation must be stated and tracked (per CLAUDE.md "Deferrals require GitHub issues"), with #81 as the existing issue.
**Confidence**: High (direct code read; the CLI's own comment agrees).

## Synthesis: recommended shape per question

| Q | Recommendation |
|---|---|
| 1 | `overdrive tunnel <workload> <port> [--alloc] [--listen]`; stdio default; one connection per process; stdin EOF is a half-close |
| 2 | HTTP/1.1 Upgrade on a new route after the guest dial succeeds; dedicated `http1_only()` CLI client with no total timeout; h2 extended CONNECT only if per-tunnel TLS cost matters |
| 3 | New consumer of `GuestStreamDial` with `DialPurpose::Relay`; `AppState` gains the dial handle; no new variant or quota |
| 4 | Any declared TCP listener of a Running VM Service; no spec field; limitation tracked by #269 |
| 5 | Server picks a Running row deterministically, `--alloc` to pin, clear error if none; close the stale-address hazard first |
| 6 | Service stop and VM exit end the stream via owner abort/vsock reset; `serve` shutdown cancels tunnel tasks via token; CLI prints one classified error; no persistent state |
| 7 | Map half-close end to end; reuse leg-S relay shape first; decide on a `GuestStream` split only if a test shows a stall |
| 8 | Blocked on server-side client-cert verification (#81); state it |

**Open questions and risks**
1. Authentication gap (Q8): feature cannot meet its own acceptance without #81.
2. Stale-address / wrong-VM risk (Q5): dial resolves by address only.
3. Duplex stall (Q7): may need new `GuestStream` surface (DESIGN decision).
4. Error reporting after 101 (Q6): raw bytes vs framed protocol (user decision).
5. Shared 4,096 relay quota with mesh (Q3).
6. Reaching a remote node: endpoint bind and reachability (Q8).
7. Sshd readiness: `Running` is not "listening"; `Refused` is the only signal.

## Validation items (spike needed before DESIGN acceptance)

Contract-shaping (run before approval, per `.claude/rules/design.md`):
- V1. Over a real `serve` + `deploy` of a VM Service with sshd on Linux 7.0 (metal): ssh shell, `scp` of a multi-hundred-MB file both directions simultaneously, byte-exact checksum; measure whether the leg-S-style relay stalls (Q7). Decides whether `GuestStream` needs a split.
- V2. Behaviour of an upgraded hyper connection under rustls when the server drops vs gracefully shuts down: does the client see close_notify vs reset (Q6); and does reqwest 0.12.28's request `timeout` end an upgraded stream (Q2).
- V3. Confirm the connection future / `TaskTracker` token behaviour for upgraded connections at `ServerHandle::shutdown` (hyper 1.9.0 / axum-server 0.7.3) (Q6).
- V4. Lease reuse timing: can `workload_addr` be re-leased to another allocation between observation read and dial (Q5).
- V5. Server-side client-cert verification refusal: observable client error shape (Q8).

Non-contract-shaping (may stay open for DELIVER): half-close with a guest that exits mid-transfer; `--listen` accept-loop limits; behaviour when the guest connect backlog is full (`TimedOut`, 1.5 s).

## Knowledge Gaps

### Gap 1: Existing prior research doc missing
**Issue**: `docs/research/networking/ssh-and-raw-tcp-access-to-workloads-comprehensive-research.md` is not in this checkout. | **Attempted**: Glob `docs/research/**/*{ssh,herdr}*` | **Recommendation**: confirm the file exists on another branch; this doc does not repeat classes (a)-(d).

### Gap 2: Northflank `ssh --proxyOnly` and Teleport `tsh proxy` not analysed
**Issue**: their documentation is on domains outside the trusted list. | **Attempted**: not fetched by policy | **Recommendation**: if needed, add the domains to the trusted config and extend Q1.

### Gap 3: kubectl pod selection rule for deployment/service targets
**Issue**: the Kubernetes task page does not state the rule [4]. | **Recommendation**: read the kubectl reference if the rule must be mirrored.

### Gap 4: OpenSSH ProxyCommand lifecycle (stdin EOF, signals)
**Issue**: the OpenSSH manual is not on a trusted domain; behaviour assumed from the cloudflared/IAP usage [2][5]. | **Recommendation**: verify with V1 on a real ssh client.

### Gap 5: Rustls client-certificate refusal specifics
**Issue**: not fetched. | **Recommendation**: V5.

## Conflicting Information

### Conflict 1: Tunnel close semantics
**Position A**: RFC 9110 §9.3.6: a tunnel closes both sides when either closes [10]. **Position B**: RFC 9113 §8.5 treats END_STREAM as equivalent to a TCP FIN, i.e. half-close [7]; TLS 1.3 allows half-close [9]; vsock supports it (kernel source above). **Assessment**: 9110's wording is about intermediaries; Overdrive controls both ends and needs half-close for SSH/scp EOF, so B governs, defined by us for the custom upgrade.

## Source Analysis

| Source | Domain | Reputation | Type | Access Date | Cross-verified |
|---|---|---|---|---|---|
| [1] fly proxy | docs.fly.io (fly.io) | High | official | 2026-11-29 | N (single page) |
| [2] IAP TCP forwarding | docs.cloud.google.com (cloud.google.com) | High | official | 2026-11-29 | N |
| [3] SSM start session | docs.aws.amazon.com | High | official | 2026-11-29 | N |
| [4] kubectl port-forward | kubernetes.io | High | official | 2026-11-29 | N |
| [5] cloudflared SSH | developers.cloudflare.com | High | official | 2026-11-29 | N |
| [6] KEP-4006 | github.com/kubernetes/enhancements | Medium-High | official project | 2026-11-29 | Y (HTTP/2 vs Upgrade matches [7]) |
| [7] RFC 9113 | rfc-editor.org | High | standard | 2026-11-29 | Y ([8]) |
| [8] RFC 8441 | rfc-editor.org | High | standard | 2026-11-29 | Y ([7]) |
| [9] RFC 8446 §6.1 | rfc-editor.org | High | standard | 2026-11-29 | N |
| [10] RFC 9110 §9.3.6 | rfc-editor.org | High | standard | 2026-11-29 | Y ([7]) |
| [11] hyper::upgrade 1.9.0 | docs.rs | High | official docs | 2026-11-29 | Y (source read) |
| [12] hyper http1 Connection 1.9.0 | docs.rs | High | official docs | 2026-11-29 | N |
| [13] tokio copy_bidirectional 1.52.1 | docs.rs | High | official docs | 2026-11-29 | N |
| [14] ADR-0173 (V-28 spike) | in-repo | High | first-party | 2026-11-29 | Y (kernel source) |
| Linux v7.0 source (`vendors/linux`) | in-repo | High | primary | 2026-11-29 | Y (ADR-0173 cites same functions) |
| axum-server 0.7.3, hyper-util 0.1.20, hyper 1.9.0, reqwest 0.12.28, axum 0.7.9 sources | local cargo registry | High | primary | 2026-11-29 | Y (docs.rs) |
| Overdrive code (lib.rs, tls_bootstrap.rs, http_client.rs, dial.rs, observation_store.rs, inbound.rs) | in-repo | High | primary | 2026-11-29 | Y |

Reputation: High 15 of 17 (88%), Medium-High 1 (KEP, github) (6%), self-cited ADR counted High. Avg ~0.97.

## Full Citations

[1] flyctl. "fly proxy". docs.fly.io. https://docs.fly.io/flyctl/proxy. Accessed 2026-11-29.
[2] Google Cloud. "Using IAP for TCP forwarding". https://docs.cloud.google.com/iap/docs/using-tcp-forwarding. Accessed 2026-11-29.
[3] AWS. "Start a session (Session Manager)". https://docs.aws.amazon.com/systems-manager/latest/userguide/session-manager-working-with-sessions-start.html. Accessed 2026-11-29.
[4] Kubernetes. "Use Port Forwarding to Access Applications in a Cluster". https://kubernetes.io/docs/tasks/access-application-cluster/port-forward-access-application-cluster/. Accessed 2026-11-29.
[5] Cloudflare. "SSH with cloudflared authentication". https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/use-cases/ssh/ssh-cloudflared-authentication/. Accessed 2026-11-29.
[6] Kubernetes SIG API Machinery. "KEP-4006: Transition from SPDY to WebSockets". https://github.com/kubernetes/enhancements/blob/master/keps/sig-api-machinery/4006-transition-spdy-to-websockets/README.md. Accessed 2026-11-29.
[7] IETF. RFC 9113 "HTTP/2" (§8.5 CONNECT, §8.6). https://www.rfc-editor.org/rfc/rfc9113.html. Accessed 2026-11-29.
[8] IETF. RFC 8441 "Bootstrapping WebSockets with HTTP/2". https://www.rfc-editor.org/rfc/rfc8441.html. Accessed 2026-11-29.
[9] IETF. RFC 8446 "TLS 1.3" §6.1. https://www.rfc-editor.org/rfc/rfc8446.html. Accessed 2026-11-29.
[10] IETF. RFC 9110 "HTTP Semantics" §9.3.6. https://www.rfc-editor.org/rfc/rfc9110.html. Accessed 2026-11-29.
[11] hyper 1.9.0. "hyper::upgrade". https://docs.rs/hyper/1.9.0/hyper/upgrade/index.html. Accessed 2026-11-29.
[12] hyper 1.9.0. "server::conn::http1::Connection". https://docs.rs/hyper/1.9.0/hyper/server/conn/http1/struct.Connection.html. Accessed 2026-11-29.
[13] tokio 1.52.1. "copy_bidirectional". https://docs.rs/tokio/1.52.1/tokio/io/fn.copy_bidirectional.html. Accessed 2026-11-29.
[14] Overdrive. `docs/product/architecture/adr-0173-host-platform-clients-reach-a-vm-port-through-an-owner-opened-vsock-flow.md`; `docs/product/architecture/adr-0010-phase-1-tls-bootstrap.md`.
Kernel (vendors/linux @ v7.0): `drivers/vhost/vsock.c:721-784`; `net/vmw_vsock/af_vsock.c:729,1179-1228`; `net/vmw_vsock/virtio_transport_common.c:1084-1098,1430-1473`; `include/uapi/linux/virtio_vsock.h:94-95`.

## Research Metadata
Duration: one session | Examined: ~40 files and 14 web pages | Cited: 22 | Cross-refs: 8 | Confidence: High 55%, Medium 35%, Low 10% | Output: docs/research/networking/operator-tcp-tunnel-comprehensive-research.md
