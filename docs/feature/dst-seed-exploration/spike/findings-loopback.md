# Spike findings: real loopback sockets under the paused-clock settle

**Verdict: WORKS, with conditions.** Real loopback TCP sockets cannot change a seeded outcome on the timeline runtime, provided a scenario follows the conditions below. Probe: `spike-scratch/dst-loopback-settle/` (commit `357daf56a`); retained log `spike-scratch/dst-loopback-settle/results/all.log`. Ran on metal, native substrate, `uname -r` = `7.0.0-48-generic`, rustc 1.95.0, tokio 1.52.1, run id `69bfd438f3ce9bc599f24d8a`.

**Question.** Can gateway scenarios #42 and #43 keep real loopback sockets on the paused-clock `current_thread` runtime, or can the paused clock advance to a deadline before loopback data reaches a waiting task?

## Source reading

### Linux v7.0: loopback delivery completes before the syscall returns

`vendors/linux` at `028ef9c9`, VERSION 7.0.0.

- **Send path.** `tcp_sendmsg` (`net/ipv4/tcp.c:1460`) → `tcp_push` (`:751`) → `tcp_write_xmit` (`net/ipv4/tcp_output.c:2966`) → `ip_finish_output2` (`net/ipv4/ip_output.c:200`) → `__dev_queue_xmit` (`net/core/dev.c:4760`). That function holds `rcu_read_lock_bh` (`:4778`) and releases it with `rcu_read_unlock_bh` (`:4890`).
- **Loopback hand-off.** `loopback_xmit` calls `__netif_rx` (`drivers/net/loopback.c:90`) → `netif_rx_internal` (`net/core/dev.c:5664`) → `enqueue_to_backlog` (`:5345`). This raises `NET_RX_SOFTIRQ` (`:4970-4977`).
- **Inline softirq processing.** `__local_bh_enable_ip` (`kernel/softirq.c:427`, `:445-450`) runs `do_softirq` (`:510`) inline. The receive path then runs in the sender's context: `tcp_v4_rcv` (`net/ipv4/tcp_ipv4.c:2147`) → `tcp_data_ready` (`net/ipv4/tcp_input.c:5621`) → `sock_def_readable` (`net/core/sock.c:3602`) → `ep_poll_callback` (`fs/eventpoll.c:1251`). All of this completes before `write()` returns.
- **Connect.** `inet_stream_connect` (`net/ipv4/af_inet.c:750-757`) holds `lock_sock`. `release_sock` → `__release_sock` (`net/core/sock.c:3196`) processes the SYN-ACK before return, so the socket is established when `connect()` returns.
- **Close and reset.** FIN goes through `tcp_close` (`tcp.c:3347`) and `tcp_send_fin` (`tcp_output.c:3803`). RST goes through `tcp_send_active_reset` (`tcp.c:3223`, `tcp_output.c:3854`). The receiver handles FIN in `tcp_fin` (`tcp_input.c:4947`).
- **When delivery is deferred to ksoftirqd instead:**
  - the softirq loop exceeds 10 restarts or 2 ms (`kernel/softirq.c:543-544`, `:645`);
  - `net_rx_action` exhausts its budget (`net/core/dev.c:7894-7949`);
  - the send happens in interrupt context;
  - RPS is enabled (`dev.c:5669`);
  - the kernel is built with `PREEMPT_RT` (`softirq.c:258`).
- **Nagle.** `tcp_nagle_check` (`tcp_output.c:2213`) holds back a second small segment until the peer ACKs. This is a hold, not a deferral.

### tokio 1.52.1: paused-clock auto-advance

- **Advance on park.** Before advancing a paused clock, the driver polls epoll once with a zero timeout. It advances the clock unless `did_wake` is set: `if clock.can_auto_advance() { park_timeout(0); if !handle.did_wake() { clock.advance(..) } }` (`runtime/time/mod.rs:262-272`).
- **In-runtime wakes don't stop it.** `did_wake` is set only by `time::Handle::unpark` (`time/handle.rs:20-33`), and a wake from inside the runtime thread never sets it (`scheduler/current_thread/mod.rs:735-750`). So a task woken by I/O and a fired timer can become ready in the same turn. The race expression then decides which one wins.
- **The main future runs first.** `block_on` polls the main future before the tasks queued in the same turn (`current_thread/mod.rs:776`, `:812`). An observer in the main future can therefore run one settle ahead of an I/O-woken task.
- **Timers advance in slot steps.** `next_expiration_time` returns the start of a timer-wheel slot, not the entry's deadline (`time/wheel/mod.rs:193`, `time/wheel/level.rs:51-73`). A 1000 ms timer is reached in steps, the first at 960 ms.

## Measurements

| Probe | Hypothesis | Predicted | Actual |
|---|---|---|---|
| K-probe: raw syscalls, 20000 iterations per case, with and without load* | Each syscall's effect is visible to the peer by the time it returns | 0 late in every case | 0 not-ready for connect, writes of 1 B to 64 KiB, FIN via `close` and `shutdown`, RST via linger-0 and via unread data, and the handshake. Nagle held a second byte 4992/5000 (4985/5000 loaded); with `TCP_NODELAY` 0/5000 |
| P1: in-runtime peer racing a deadline D, N = 400 per cell | The timer never wins when D is at least 2 ms | 0 | 0 for D ≥ 2 ms on both builds, with and without load. At D = 1 ms the result depends on the race shape (see below) |
| P1: peer on an OS thread outside the runtime | The timer can win | some wins | Timer won 400/400 for every D from 1 to 1000 ms. The verdict is wrong |
| P1: two small writes without `TCP_NODELAY` | Nagle can hold the second write | some timer wins | 960/1000 at D = 1 ms, 200/1000 at D = 50 ms; 0 with `TCP_NODELAY` |
| P2: copy of the #42/#43 evaluators on real sockets, 100 seeds × 2 evaluators × twin | No twin mismatch and no failing verdict | 0 / 0 | `twin_mismatches=0 failing_verdicts=0` in every variant: legacy unpaused, paused unchanged, paused with a settle after each `SimClock::tick`, and paused under load on CPU 0. The unloaded variants ran on both stable and `tokio_unstable` builds |

\* Load: 16 loopback flood threads, 6 busy threads pinned to the probe's CPU, and 128 busy threads elsewhere. It pushed 10.6 M packets, but softnet `time_squeeze` stayed at 0, so the ksoftirqd deferral path was never exercised.

**P1 at D = 1 ms, by race shape:**
- `timeout()`, which polls the value first: the timer won 0/400.
- Unbiased `select!`: the timer won 201/400. Run twice with the same seed, 210/400 runs differed on stable tokio and 0/400 with `tokio_unstable` + `rng_seed`.
- Biased timer-first `select!`: the timer won 400/400.

**Settle count.** With one settle, the observer ran ahead of the I/O-woken task in 400/400 runs; with two settles, in 0.

**Harness gap.** `TcpListener::bind` panics with "IO is disabled" under the harness `paused_runtime`, because it enables time only (`crates/overdrive-sim/src/harness.rs:425-429`).

**Why the gateway is safe.** Every production deadline in the gateway is a `Clock` port sleep (`connector.rs:94`, `application.rs:514` and others). `SimClock` timers fire only on `SimClock::tick`, never on tokio's auto-advance. The only `tokio::time` uses in `crates/overdrive-gateway/src` are in tests.

## Conditions for a scenario using real loopback sockets

1. The timeline runtime enables I/O (`enable_all()`).
2. No tokio deadline of 1 ms or less races real I/O. Deadlines are `Clock` port sleeps, driven by `SimClock::tick`.
3. Every socket peer runs inside the runtime. A peer on an OS thread makes the verdict wrong.
4. Small writes set `TCP_NODELAY`, or each message is written once.
5. A scenario observes only after the I/O-woken task has run: two settles per hop, or a bounded poll until the expected state.

## Not shown

- The ksoftirqd deferral path was not provoked, and RPS was not checked on the box.
- Only one kernel was tested (7.0.0-48).
- P2 ran a copy of the evaluators, because `evaluate_*` is `pub(crate)`, not the in-tree call path.

## Gate recommendation

**Drop decision 1a** (listener and connect ports in `overdrive-gateway`). Real loopback sockets pass `testing.md` § "Real I/O is allowed in DST when it cannot change a seeded outcome" under the conditions above. A port added only to remove them would be production shaped by simulation. Instead, enable I/O in the timeline runtime and pin the five conditions in the feature-delta.
