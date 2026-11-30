# E20 — two 512 MiB files move in opposite directions at once through the tunnel byte-exactly, stdin EOF completes a remote command, and two sessions run side by side

**Surface:** E (end-to-end through a real deployment), with O · **KPI:** K2 (feature delta) · **Status:** `pending` · **Different-fox review:** not yet

<!-- Status rationale: authored before any implementation evidence exists. Do not set `satisfied` from the authoring or implementing agent. -->

## Expectation

With `herdr-box` deployed as in E19 and the same one-line `ProxyCommand`, one recorded run shows:

1. **Both directions at once, byte-exact.** Ana uploads a 512 MiB file with `scp` while downloading a different 512 MiB file with `scp`, both active at the same time. The `sha256sum` of each file on the receiving side equals the source's. Both `scp` commands exit 0 and neither stalls (each transfer's start and end wall-clock are recorded so overlap is visible).
2. **Half-close is preserved.** `ssh herdr-box 'cat > /work/notes.txt' < notes.txt` returns, and the guest file has the same sha256 and size as `notes.txt`. The remote command completes because stdin EOF reached the guest while the other direction stayed open.
3. **Concurrent sessions do not interfere.** With one interactive `ssh herdr-box` shell open and responsive, a second `ssh herdr-box` runs a transfer; the first shell still answers a command during and after it, and both finish. Two tunnel processes exist during the overlap and none remains afterwards.

This is one point-in-time receipt with a small, fixed set of contrasting cases (two large files, one pipe, two sessions). It reports no throughput, latency or failure-rate figure and is not a benchmark or a cohort; the early-responder and sustained-load properties are held by the test tiers.

What would refute it: any sha256 mismatch or size difference; a stalled or hung `scp`; the `cat` command not returning, or returning with a truncated file; the first session unresponsive while the second transfers; a leftover tunnel process; a stdout byte from a tunnel process that is not part of the ssh byte stream.

- Anchor: docs/feature/operator-tcp-tunnel/feature-delta.md US-OTT-2 acceptance criteria (512 MiB each way concurrently; stdin EOF is a half-close; two simultaneous sessions)
- Anchor: docs/feature/operator-tcp-tunnel/feature-delta.md K2; DD-3 (length-framed DATA/HALF_CLOSE), DD-4 (owned-halves split), C3 (frame contract)
- Anchor: docs/product/architecture/adr-0366-after-the-upgrade-the-tunnel-carries-length-framed-data-half-close-and-end-with-a-cause.md
- Anchor: docs/product/architecture/adr-0367-guest-stream-can-be-split-into-independent-read-and-write-halves.md
- Anchor: docs/product/journeys/tunnel-into-a-vm-service.yaml step 4

## Verification

Substrate: native bare-metal KVM host, Linux 7.0, `cargo xtask metal run --exclusive -- env KEY=VALUE ... verification/harness/run-expectation.sh E20`. Prerequisite: the E19 guest image (sshd, scp/sftp server, `sha256sum`, `cat`, space for about 1 GiB) deployed through `overdrive serve` and `overdrive deploy`. Source files are generated with fixed content so their digests are recorded before transfer. Records SHA, dirty state, `uname -r`, verbatim output, both digests per file, transfer times, process lists before/during/after. No `overdrive-*` crate is linked.

## Evidence

Not captured. This README is the authored expectation only.
