# E22 — an open tunnel ends with a classified one-line cause and nothing left behind, and a tunnel after `workload restart` lands on the new instance

**Surface:** E (end-to-end through a real deployment), with O and R (control-plane convergence) · **KPI:** K3, K5, K7 (feature delta) · **Status:** `partial` (sub-claims not demonstrated as authored: 3 (guest-initiated clean close) not demonstrated) · **Different-fox review:** done, 2026-12-01 (see below)

<!-- Status rationale: evidence captured 2026-12-01 by the implementing session; status set after independent different-fox review on 2026-12-01 (partial (sub-claims not demonstrated as authored: 3 (guest-initiated clean close) not demonstrated)). -->

## Expectation

With `herdr-box` deployed as in E19 (same `ProxyCommand` stanza), one recorded run shows four contrasting endings of an open `ssh herdr-box` session, each on a fresh session, each captured with the ssh exit status, the verbatim stderr line printed by `overdrive tunnel`, the elapsed time from the trigger to ssh exiting, and `ps` for tunnel processes afterwards:

1. **Service stop.** `overdrive job stop herdr-box`: ssh exits non-zero within 10 seconds of the Service reaching Terminated, stderr carries the one line "the instance was stopped, replaced, or its guest network was paused by the node; connection closed" after the `overdrive tunnel: ` prefix, and no tunnel process remains.
2. **`serve` restart.** `overdrive serve` is shut down: ssh exits non-zero within 10 seconds of shutdown beginning, stderr carries either "overdrive serve is shutting down; the connection to serve was lost" or "lost the connection to overdrive serve" (whichever the product emits; both are the classified serve-gone causes), and no tunnel process remains. After `serve` is started again no tunnel record, listener or process from the old session is present.
3. **Guest-initiated close.** `sudo poweroff` inside the session: the tunnel exits without any platform-fault line ("the guest reset the connection" and the serve-gone and allocation-ended lines are absent); the outcome (status of `ssh` and of the tunnel process) is recorded as observed, and no leftover tunnel process remains.
4. **Replacement instance.** Before and after `overdrive workload restart herdr-box` (waiting for `Stable`), `ssh herdr-box 'cat /proc/sys/kernel/random/boot_id'` returns two different values, and the second session is on the new instance. `overdrive tunnel herdr-box 22 --alloc <old alloc id>` after the restart is refused with a message that names `overdrive workload describe` (the pinned allocation is not a Running instance).

The causes in (1) and (2) are distinct from each other and from every E19 refusal. The capture is one run of each ending, not a cohort and not a timing distribution; the bound is read as "within 10 s", not measured as a figure.

What would refute it: any ending that hangs past the bound or exits 0 after a Service stop or `serve` shutdown; an unclassified or wrong cause line; a platform-fault line on a guest-initiated close; a surviving tunnel process, listener or record; the same `boot_id` before and after the restart; the old allocation accepted after the restart.

- Anchor: docs/feature/operator-tcp-tunnel/feature-delta.md US-OTT-3 acceptance criteria (stop and serve shutdown end a tunnel within the bound with a classified stderr line and non-zero exit; guest close is not a platform error; no state remains)
- Anchor: docs/feature/operator-tcp-tunnel/feature-delta.md US-OTT-4 acceptance criteria (a tunnel never reaches a non-current instance); K3, K5, K7; DD-6, DD-8; C1 stderr table, C6 teardown contract (10 s bound)
- Anchor: docs/product/architecture/adr-0379-a-tunnel-supervisor-owns-every-live-tunnel-session-and-serve-shutdown-cancels-it-first.md
- Anchor: docs/product/architecture/adr-0377-the-tunnel-dials-an-allocation-not-an-address-and-selects-a-running-instance-deterministically.md
- Anchor: docs/product/architecture/adr-0374-after-the-upgrade-the-tunnel-carries-length-framed-data-half-close-and-end-with-a-cause.md
- Anchor: docs/product/journeys/tunnel-into-a-vm-service.yaml step 5

## Verification

Substrate: native bare-metal KVM host, Linux 7.0, `cargo xtask metal run --exclusive -- env KEY=VALUE ... verification/harness/run-expectation.sh E22`. Prerequisite: the E19 guest image with sshd and a passwordless `poweroff` for the login account. The capture needs control of `serve`'s lifecycle (the runner starts and restarts its own `serve`, with teardown on every exit path) and records SHA, dirty state, `uname -r`, verbatim stderr and statuses, timestamps for trigger and exit, `ps` output, and both `boot_id` values. Evidence is append-only within the run (`.claude/rules/testing.md` § "Diagnostic history"). No `overdrive-*` crate is linked.

## Evidence

Authoritative run: `evidence/run-20261201T161124Z/` (`capture.log` holds every attempt). Captured 2026-12-01 on the native-metal host (`uname -r` 7.0.0-38-generic, `systemd-detect-virt` = `none`, substrate `native`), source SHA `22d9a8f52f8259ff73a34faa9cb372c720972d49`. The tracked tree was clean; the only working-tree changes were the untracked capture files themselves (`runner.sh`, `execution-substrate`, `evidence/`, `verification/harness/ssh-guest-image/`, `verification/harness/tunnel-capture-lib.sh`; see `evidence/dirty-status.txt`). Built `target/debug/overdrive` sha256 `dce8b248fcc4f6d17f43784d282c0d80fd4660805b3e142e085ce4ca4649a251`. Command: `cargo xtask metal run --exclusive -- env OVERDRIVE_BPF_NATIVE=1 verification/harness/run-expectation.sh <ID>`. Guest `uname -r` is `7.0.0-38-generic` (the guest boots the host kernel image).

**Guest image** (built by `verification/harness/ssh-guest-image/prepare.sh`, bring-your-own per #259's absence): the service-kind VM bundle's private kernel/rootfs with the production `overdrive-init` as `/sbin/init`, grown to 3 GiB, with Alpine minirootfs 3.24.4 (sha256 `cdaa38cb...3012`) and `openssh-server`/`openssh-client`/`openssh-sftp-server` 10.3_p1-r2 unpacked over it, host keys generated at build time, root login by a per-run ed25519 key (password login off), herdr v0.9.5 (static, sha256 `14d9e8bc...929d`) at `/usr/local/bin/herdr`. The Service runs `/bin/sh /opt/overdrive/ssh-box-start.sh` (mounts devpts, `exec sshd -D -e`) and declares TCP/22. The ssh client is the host's stock `OpenSSH_10.2p1`.

**Harness deviations to read with the evidence.** (1) The ssh config file holds exactly one `Host <name>` / `ProxyCommand overdrive tunnel <name> 22` stanza per Service name used; identity file, `known_hosts` and `StrictHostKeyChecking=yes` are passed as `-i`/`-o` flags because the capture runs as root on a shared box whose `/root/.ssh` must not be touched. (2) `overdrive` on the ProxyCommand's `PATH` is a thin bash wrapper that runs the built binary with stdio untouched, forwards HUP/TERM, and appends the tunnel's own exit status to `tunnel-exits.log`; `pgrep` therefore shows two processes (wrapper + binary) per tunnel. (3) `ss -ltn` lists the node's own `serve` listeners (127.0.0.1:7644 and two ephemeral loopback ports), present in all samples.

Each ending ran on a fresh Service (`herdr-stop`, `herdr-serve`, `herdr-poweroff`, `herdr-guestclose`, `herdr-box`, each with the same one-stanza ProxyCommand shape) with an open interactive `ssh -tt` session that had printed its `boot_id` first. Earlier runs are kept: `run-20261201T150522Z` (my feed expanded `$(cat boot_id)` locally, so the "session up" check matched before the session existed; ignore) and `run-20261201T151802Z` (valid for stop/serve/poweroff before the extra close case was added).

**1. Service stop** (`overdrive job stop herdr-stop`): ssh exit status `255`; the session ended `0.04 s` after the stop command returned and `0.41 s` before the Service was first observed `Terminated`. Terminal: `overdrive tunnel: the instance was stopped, replaced, or its guest network was paused by the node; connection closed`. No tunnel process afterwards.

**2. `serve` shutdown** (SIGTERM to the serve process group): ssh status `255`, ended `0.03 s` after the signal; terminal: `overdrive tunnel: overdrive serve is shutting down; the connection to serve was lost`; no tunnel process. After serve was started again: no tunnel process (the `ss -ltn` taken then was not compared to the earlier baseline, which predates `serve`), and the only change in the data directory listing was the re-launch of the Service's own clone-staging rootfs file (`alloc-herdr-serve-0.img` -> `-1.img`); no tunnel record or file.

**3. Guest-initiated close.** (a) plain `poweroff` in the session (as root, so no `sudo`): nothing happened for 15 s, the session stayed alive (`STILL-ALIVE-AFTER-PLAIN-POWEROFF` was echoed back), so the guest's `poweroff` does not stop this guest. (b) `poweroff -f` (immediate VM power-off): ssh status `255`; terminal `overdrive tunnel: the guest reset the connection`; tunnel status `rc=1`; no leftover process. (c) a guest-side close that leaves the VM running (`kill $PPID`, ending the sshd session process): ssh status `255`, terminal `overdrive tunnel: the guest reset the connection`, tunnel `rc=1`, the Service stayed `Running`; no leftover process. **These two outcomes carry the "guest reset the connection" line, which sub-claim 3 as authored said would be absent.** They are recorded as observed; the feature delta (C6) classes a guest VM exit or abort with the lease still Active as `GuestReset`, so the observation matches the design text but not the README's sub-claim. The serve-gone and allocation-ended lines were absent in both.

**4. Replacement instance** (`overdrive workload restart herdr-box`, waiting for `Running`/`Stable`):

```
old allocation id=alloc-herdr-box-0   boot_id before restart: a93d0a7f-4834-4c36-830d-07de7272caab
new allocation id=alloc-herdr-box-1   boot_id after restart:  f6838452-c8b8-4826-a399-640a5d6ce504
RESULT boot_id differs: second session is on the new instance
overdrive tunnel herdr-box 22 --alloc alloc-herdr-box-0 -> exit=1, stdout 0 bytes,
  stderr: overdrive tunnel: the named allocation is not a Running instance of this workload; run `overdrive workload describe` to list its allocations
```

The four ending lines are distinct from each other and from every E19 refusal. Timing is reported as "within 10 s" only; the observed gaps are fractions of a second.

### Different-fox review

- **Date:** 2026-12-01. **Reviewer:** independent nw reviewer (not the capturing agent). **Verdict:** PARTIALLY SATISFIED (status `partial`).
- **Held:** sub-claim 1 (Service stop gives the `AllocationEnded` line; `Terminated` observed 0.41 s after the session ended, within 10 s), sub-claim 2 (`serve` restart gives the `ServeShutdown` line, nothing left behind) and sub-claim 4 (restart lands on a new instance: `boot_id` `a93d0a7f...` to `f6838452...`; the old allocation is refused with a message naming `workload describe`).
- **Not demonstrated:** sub-claim 3. As authored ("guest powers off cleanly, exit 0") it was mis-specified against the approved design: with the lease Active, a VM-level reset is `GuestReset` (C3 rule 4 / C6), and only a clean guest-first close is `Completed`. Observed: plain `poweroff` did nothing in this guest image (`STILL-ALIVE-AFTER-PLAIN-POWEROFF`); `poweroff -f` (a VM reset) gave "the guest reset the connection", exit 1, which is design-correct; `kill $PPID` gave `GuestReset` with the cause indeterminate from the evidence. No clean guest-first close was captured.
- **Correction to this README:** the post-restart `ss -ltn` was not identical to a baseline taken before `serve` started (the baseline predates `serve`); the Evidence text above is corrected to say what was compared.
- Authored Expectation text and raw evidence are unchanged.
