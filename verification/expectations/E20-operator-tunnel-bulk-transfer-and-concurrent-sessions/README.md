# E20 — two 512 MiB files move in opposite directions at once through the tunnel byte-exactly, stdin EOF completes a remote command, and two sessions run side by side

**Surface:** E (end-to-end through a real deployment), with O · **KPI:** K2 (feature delta) · **Status:** `partial` (sub-claims not demonstrated as authored: claim 3 held only weakly) · **Different-fox review:** done, 2026-12-01 (see below)

<!-- Status rationale: evidence captured 2026-12-01 by the implementing session; status set after independent different-fox review on 2026-12-01 (partial (sub-claims not demonstrated as authored: claim 3 held only weakly)). -->

## Expectation

With `herdr-box` deployed as in E19 and the same one-line `ProxyCommand`, one recorded run shows:

1. **Both directions at once, byte-exact.** Ana uploads a 512 MiB file with `scp` while downloading a different 512 MiB file with `scp`, both active at the same time. The `sha256sum` of each file on the receiving side equals the source's. Both `scp` commands exit 0 and neither stalls (each transfer's start and end wall-clock are recorded so overlap is visible).
2. **Half-close is preserved.** `ssh herdr-box 'cat > /work/notes.txt' < notes.txt` returns, and the guest file has the same sha256 and size as `notes.txt`. The remote command completes because stdin EOF reached the guest while the other direction stayed open.
3. **Concurrent sessions do not interfere.** With one interactive `ssh herdr-box` shell open and responsive, a second `ssh herdr-box` runs a transfer; the first shell still answers a command during and after it, and both finish. Two tunnel processes exist during the overlap and none remains afterwards.

This is one point-in-time receipt with a small, fixed set of contrasting cases (two large files, one pipe, two sessions). It reports no throughput, latency or failure-rate figure and is not a benchmark or a cohort; the early-responder and sustained-load properties are held by the test tiers.

What would refute it: any sha256 mismatch or size difference; a stalled or hung `scp`; the `cat` command not returning, or returning with a truncated file; the first session unresponsive while the second transfers; a leftover tunnel process; a stdout byte from a tunnel process that is not part of the ssh byte stream.

- Anchor: docs/feature/operator-tcp-tunnel/feature-delta.md US-OTT-2 acceptance criteria (512 MiB each way concurrently; stdin EOF is a half-close; two simultaneous sessions)
- Anchor: docs/feature/operator-tcp-tunnel/feature-delta.md K2; DD-3 (length-framed DATA/HALF_CLOSE), DD-4 (owned-halves split), C3 (frame contract)
- Anchor: docs/product/architecture/adr-0374-after-the-upgrade-the-tunnel-carries-length-framed-data-half-close-and-end-with-a-cause.md
- Anchor: docs/product/architecture/adr-0375-guest-stream-can-be-split-into-independent-read-and-write-halves.md
- Anchor: docs/product/journeys/tunnel-into-a-vm-service.yaml step 4

## Verification

Substrate: native bare-metal KVM host, Linux 7.0, `cargo xtask metal run --exclusive -- env KEY=VALUE ... verification/harness/run-expectation.sh E20`. Prerequisite: the E19 guest image (sshd, scp/sftp server, `sha256sum`, `cat`, space for about 1 GiB) deployed through `overdrive serve` and `overdrive deploy`. Source files are generated with fixed content so their digests are recorded before transfer. Records SHA, dirty state, `uname -r`, verbatim output, both digests per file, transfer times, process lists before/during/after. No `overdrive-*` crate is linked.

## Evidence

Authoritative run: `evidence/run-20261201T150106Z/` (`capture.log`, append-only, holds every attempt). Captured 2026-12-01 on the native-metal host (`uname -r` 7.0.0-38-generic, `systemd-detect-virt` = `none`, substrate `native`), source SHA `22d9a8f52f8259ff73a34faa9cb372c720972d49`. The tracked tree was clean; the only working-tree changes were the untracked capture files themselves (`runner.sh`, `execution-substrate`, `evidence/`, `verification/harness/ssh-guest-image/`, `verification/harness/tunnel-capture-lib.sh`; see `evidence/dirty-status.txt`). Built `target/debug/overdrive` sha256 `dce8b248fcc4f6d17f43784d282c0d80fd4660805b3e142e085ce4ca4649a251`. Command: `cargo xtask metal run --exclusive -- env OVERDRIVE_BPF_NATIVE=1 verification/harness/run-expectation.sh <ID>`. Guest `uname -r` is `7.0.0-38-generic` (the guest boots the host kernel image).

**Guest image** (built by `verification/harness/ssh-guest-image/prepare.sh`, bring-your-own per #259's absence): the service-kind VM bundle's private kernel/rootfs with the production `overdrive-init` as `/sbin/init`, grown to 3 GiB, with Alpine minirootfs 3.24.4 (sha256 `cdaa38cb...3012`) and `openssh-server`/`openssh-client`/`openssh-sftp-server` 10.3_p1-r2 unpacked over it, host keys generated at build time, root login by a per-run ed25519 key (password login off), herdr v0.9.5 (static, sha256 `14d9e8bc...929d`) at `/usr/local/bin/herdr`. The Service runs `/bin/sh /opt/overdrive/ssh-box-start.sh` (mounts devpts, `exec sshd -D -e`) and declares TCP/22. The ssh client is the host's stock `OpenSSH_10.2p1`.

**Harness deviations to read with the evidence.** (1) The ssh config file holds exactly one `Host <name>` / `ProxyCommand overdrive tunnel <name> 22` stanza per Service name used; identity file, `known_hosts` and `StrictHostKeyChecking=yes` are passed as `-i`/`-o` flags because the capture runs as root on a shared box whose `/root/.ssh` must not be touched. (2) `overdrive` on the ProxyCommand's `PATH` is a thin bash wrapper that runs the built binary with stdio untouched, forwards HUP/TERM, and appends the tunnel's own exit status to `tunnel-exits.log`; `pgrep` therefore shows two processes (wrapper + binary) per tunnel. (3) `ss -ltn` lists the node's own `serve` listeners (127.0.0.1:7644 and two ephemeral loopback ports), present in all samples.

**First attempt, kept as evidence (`run-20261201T122810Z/`).** With a 1024 MiB guest the transfers failed: `scp-up.out` and `scp-down.out` each carry `overdrive tunnel: the guest reset the connection` on line 2, and the sha256 digests did not match. The evidence does not establish the cause; no cause is claimed here. The capture was repeated with `memory = "4096MiB"` and everything else equal.

**Claim 1: both directions at once, byte-exact** (`run-20261201T150106Z`). `up.bin` = 536870912 bytes generated on the host (AES-256-CTR keystream), `down.bin` = 536870912 bytes created in the guest from `/dev/urandom`; digests taken before transfer.

```
upload source up.bin bytes=536870912 sha256=b43a2871029e482847cf307d23abaa85c13ea20d17905a313492a21bc3d870cb
download source /work/down.bin sha256=33ec5bf75d22da2fad9db70a31cec2fe49be4d357fb68cffbf37f451e0f9c018
scp upload   start=1796137288.299 end=1796137296.221 rc=0
scp download start=1796137288.304 end=1796137295.979 rc=0
RESULT overlap seconds (both active)=7.67 up_duration=7.92s down_duration=7.67s
upload   guest  sha256=b43a2871029e482847cf307d23abaa85c13ea20d17905a313492a21bc3d870cb  MATCH
download host   sha256=33ec5bf75d22da2fad9db70a31cec2fe49be4d357fb68cffbf37f451e0f9c018  MATCH size=536870912
```

Both `scp` commands exited 0; the tunnel process list during the transfer showed two tunnels, and `none` afterwards. (Durations are recorded only to show overlap; no throughput claim is made.)

**Claim 2: half-close.** `ssh herdr-box 'cat > /work/notes.txt' < notes.txt` (1048577 bytes of random data) returned rc `0` after 0.21 s; the guest file has the same sha256 `99be4f18d93ab7e9ede1e7e31b80d50178d554722b584a03fed972131c853f3b` and size `1048577`.

**Claim 3: concurrent sessions.** An interactive session A answered a ping every 3 s (`A-ping-N-<epoch>` lines in `session-A.typescript`: 4 ping lines) while session B ran `scp` of the 512 MiB file (`scp-b.rc` 0, guest sha256 of `up-b.bin` = `b43a2871...d870cb`, equal to the source). `pgrep` showed one tunnel before B, two during the overlap, none after; A answered a command after B finished (`A-AFTER-B` marker present) and exited with status 0.

Observation: the `tunnel-exits.log` statuses are `rc=129` (ssh's HUP at exit), as in E19.

### Different-fox review

- **Date:** 2026-12-01. **Reviewer:** independent nw reviewer (not the capturing agent). **Verdict:** PARTIALLY SATISFIED (status `partial`).
- **Held:** claim 1 (512 MiB `scp` both ways overlapping 7.67 s, sha256 match both directions; `run-20261201T150106Z/capture.log`) and claim 2 (stdin pipe, rc 0, sha256 match).
- **Held weakly:** claim 3 (two concurrent sessions). Tunnel count was 2 during the overlap and none after, and `A-AFTER-B` is present, but only about one ping is provably inside B's window because of guest-clock skew.
- **Corrections to this README:** session A's `capture.log` records "answered 4 pings", not 10 (corrected above). The first-attempt paragraph is rewritten to state only what the evidence shows.
- Authored Expectation text and raw evidence are unchanged.
