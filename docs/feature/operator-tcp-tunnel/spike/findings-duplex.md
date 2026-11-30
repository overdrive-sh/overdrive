# V1 findings — duplex relay over a guest vsock stream (DD-4, ADR-0375)

**Verdict: the serial leg-S-shaped relay STALLS.** Early-responder case: 0 of 64 MiB of the reply delivered in 20 s (biased, leg-S's exact `select!`), 64 KiB of 64 MiB with a fair select. Two independent pumps deliver the full 64 MiB in 1.0 s (first sample) while the client is still sending. Under both-way 512 MiB bulk the serial relay does not stall and is sha256-equal; its throughput cost is small and only visible in the biased (leg-S) form. **DD-4 stands; the hypothesis is confirmed for the stall and only weakly for throughput.**

Kernel: `uname -r` = `7.0.0-38-generic` (metal host, 16 CPUs, KVM; guest kit `kernel_release=7.0.0-38-generic`). Repo sha `1983e5d4dd7184246a0ab8f9c1aadc2af82effdd` (+ uncommitted docs; probe code is under `spike-scratch/operator-tunnel-duplex/`). Evidence: `spike-scratch/operator-tunnel-duplex/evidence/{full2,bulk3}/run.log`.

## Hypothesis / prediction / falsification (verbatim from feature-delta V1)

- **H:** a serial single-task relay deadlocks when the guest writes a large reply and stops reading while the client keeps sending (HTTP early-response shape) and also costs throughput under both-way bulk.
- **P:** serial relay delivers 0 bytes of the reply until the client stops sending; independent pumps deliver it.
- **F:** the serial relay delivers the full reply while the client is still sending, with sha256-equal bulk both ways at no throughput loss -> no split needed, DD-4 withdrawn.

## What was and was not exercised (reduced shape, stated honestly)

Exercised for real: a production-init guest (guest kit, `GuestImageSpec::benchmark()` + one extra file) booted by `run_in_guest_program` under Cloud Hypervisor on the 7.0 metal kernel; a real vhost-vsock AF_VSOCK stream between host and a guest process; the host side driven the way `HostGuestStream` drives V_h (`AsyncFd` + `recv`/`send` with `MSG_DONTWAIT`, `shutdown(SHUT_WR)`); kernel vsock credit flow control in both directions.

Not exercised: `overdrive serve` / `deploy`, sshd/scp, the production `GuestStreamDial` pairing (guest forwarder module, flow-stream pairing, watch records). The host stream here is the socket the host *accepts* from a guest-initiated connect, not the one the host *dials* (V_h); both are ordinary AF_VSOCK stream sockets with the same transport and credit scheme. `HostGuestStream` itself is private to `overdrive-control-plane`, so its read/write/shutdown_write core was copied into the probe (`GuestIo`, minus the watch). The "client" is a loopback TCP pair, not HTTPS/ssh. The stall mechanism (a relay task parked in a write the guest will never drain) does not depend on any of the unexercised parts. The guest application is a probe program (`guestside`), not sshd.

Candidates (same host, same fd handling, 16 KiB buffers as leg-S `inbound.rs`):
- **A** serial relay: one task, `tokio::select! { biased; client.read, guest.read }`, each write awaited inline (leg-S shape, `mtls/inbound.rs::relay_guest_stream`).
- **A2** same relay with a fair `select!` (no `biased;`), added to show the stall is not an artifact of the bias.
- **B** two tasks over the same guest fd (probe-local split via `Arc<GuestIo>`): client->guest pump and guest->client pump.

## Early-responder (guest reads a 64 KiB head, writes a 64 MiB reply, then stops reading; client keeps sending; 20 s window)

Real output (run `ef391f19767c4855690ded90`, `evidence/full2/run.log`), t=1s and t=20s rows plus RESULT lines:

```
=== EARLY-RESPONDER candidate=A-serial-leg-S-biased
  t= 1s client_bytes_accepted_by_relay=    3014656 reply_bytes_delivered=         0
  t=20s client_bytes_accepted_by_relay=    3014656 reply_bytes_delivered=         0
  RESULT cand=A-serial-leg-S-biased reply_delivered=0/67108864 first_reply_byte_at=None full_reply_at=None client_still_sending=true
  console| GUEST head_read=65536 t=733.27µs
=== EARLY-RESPONDER candidate=A2-serial-fair-select
  t= 1s client_bytes_accepted_by_relay=    3145728 reply_bytes_delivered=     65536
  t=20s client_bytes_accepted_by_relay=    3145728 reply_bytes_delivered=     65536
  RESULT cand=A2-serial-fair-select reply_delivered=65536/67108864 first_reply_byte_at=Some(1.000874886) full_reply_at=None client_still_sending=true
=== EARLY-RESPONDER candidate=B-two-pumps
  t= 1s client_bytes_accepted_by_relay=    2949120 reply_bytes_delivered=   67108864
  t=20s client_bytes_accepted_by_relay=    2949120 reply_bytes_delivered=   67108864
  RESULT cand=B-two-pumps reply_delivered=67108864/67108864 first_reply_byte_at=Some(1.001586828) full_reply_at=Some(1.001587198) client_still_sending=true
  console| GUEST reply_written=67108864 sha256=d2886c910cab8fd0f6bde2c57e167e8319713ab0c9e2e1cf696f6aeda6324653 t=136.112906ms
```

(The first-run smoke, run `60bc5c71f14306de5c587a01`, gave the same A/B result: A 0/64 MiB, B 64 MiB at the first sample.) Delivery is sampled once per second, so `first_reply_byte_at`/`full_reply_at` of ~1.0 s means "by the first sample"; the guest reports its 64 MiB write finished 136 ms after connect.

Predicted vs actual: P said A delivers 0 bytes. Actual: A delivers 0 (biased) or 64 KiB (fair), constant for the whole 20 s window, i.e. no progress while the client is still sending; B delivers the full reply. The relay's total client intake freezes at ~3 MiB, the sum of the vsock/TCP buffers: the relay is parked in `guest.write_all` toward a guest that is not reading and never returns to read the guest. Stall is permanent while the client sends (client_still_sending=true at t=20 s); the guest only exits at its own 28 s hold. A client that stops sending would unblock A; the probe did not test that recovery.

## Both-way bulk (512 MiB each way concurrently, sha256 both ways, wall time from first client write)

Real output, two independent runs (`evidence/full2`, `evidence/bulk3`), one guest boot each, single sample per candidate per run:

| candidate | run | client_tx_done | client_rx_done (wall) | process CPU (user+sys) | sha256 both ways |
|---|---|---|---|---|---|
| A biased (leg-S) | full2 | 1.21 s | 2.13 s | 1.85 s | equal |
| A biased (leg-S) | bulk3 | 1.25 s | 2.05 s | 2.02 s | equal |
| A2 fair | full2 | 1.17 s | 1.30 s | 2.67 s | equal |
| A2 fair | bulk3 | 1.16 s | 1.30 s | 2.49 s | equal |
| B two pumps | full2 | 0.96 s | 1.09 s | 2.57 s | equal |
| B two pumps | bulk3 | 1.17 s | 1.27 s | 2.80 s | equal |

```
HOST cand=B-two-pumps client_tx_done=0.96s client_rx_done=1.09s rx_bytes=536870912/536870912 process_cpu=2.57s
VERIFY guest_rx_sha256==client_tx_sha256: true
VERIFY client_rx_sha256==guest_tx_sha256: true
VERIFY rx_bytes complete both ways: host=true guest=true
```

CPU is `getrusage(RUSAGE_SELF)` for the harness process and includes the client's own data generation and sha256 (identical work in every candidate) and the loopback TCP leg; it is not an isolated relay-thread figure. Wall time is the cleaner signal. Reading it: bulk does not deadlock under any candidate; the biased leg-S shape finishes the reply direction ~0.75-0.9 s later (about 1.7x the wall time) than the pumps because the client-first bias starves the guest->client direction until the client finishes sending; the fair serial form is within 0-20% of the pumps' wall time. n=2 per candidate; the run-to-run spread of B (1.09 vs 1.27 s) is about as large as the A2-vs-B gap, so only the A-biased gap and the early-responder stall are outside noise.

## Edge cases

- Half-close was exercised in bulk (client `shutdown(Write)` -> `shutdown(SHUT_WR)` to the guest, guest `SHUT_WR` -> client EOF) and passed in all candidates; vsock `shutdown_write` delivery (ADR-0173 V-28) is discharged for this path.
- Not measured: owner abort / VMM-exit reset behaviour, the 120 s relay deadline, ssh/scp protocol behaviour, the guest-dial pairing, concurrency of several tunnels, recovery of A when the client stops sending.
- Only one early-responder shape (guest stops reading after a 64 KiB head). A guest that reads slowly rather than not at all degrades A in proportion (each stalled write holds the guest->client direction), not measured.

## Design implication for DD-4

The serial single-task relay couples the directions and cannot deliver a reply while a write toward a non-reading guest is pending, with no way out except the client stopping. A generic tunnel to any declared TCP listener reaches this with any early-responding server (HTTP error replies, a banner plus reject). The split is necessary, not preferred: DD-4 (owned read/write halves, one pump task per direction) is confirmed, and the probe shows the shape works over the real vsock stream (shared fd, independent readiness per direction). Throughput is a secondary argument: the biased leg-S select costs ~0.8 s on a ~1.2 s transfer; a fair select removes most of it. Leg-S itself is not changed by this finding (out of scope); it carries the same latent coupling.

## Gate recommendation

PASS: DD-4 contract-shaping validation held (stall confirmed, split fixes it on the 7.0 metal kernel); proceed with ADR-0375, noting the reduced shape (no serve/deploy/sshd) in the decision request.
