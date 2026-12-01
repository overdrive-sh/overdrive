# E21 — `herdr --remote herdr-box` attaches to the dev box through the tunnel

**Surface:** E (end-to-end through a real deployment) · **KPI:** K6 (feature delta) · **Status:** `satisfied` · **Different-fox review:** done, 2026-12-01 (see below)

<!-- Status rationale: evidence captured 2026-12-01 by the implementing session; status set after independent different-fox review on 2026-12-01 (satisfied). -->

## Expectation

With `herdr-box` deployed as in E19, running a guest image that contains both sshd and the herdr server, and the same one-line `ProxyCommand` stanza, one recorded run shows `herdr --remote herdr-box` attaching and displaying the remote server's pane list (a terminal capture or herdr's own output, verbatim), with the attach reaching the guest only through the tunnel: the node's `ss -ltn` set is unchanged before, during and after, and no setup beyond the `ProxyCommand` line was added.

Edge cases and non-effects: herdr's own connection handling, reconnect and rendering are not under test; the claim is only that the real remote dev tool, using Ana's existing ssh config, works over the tunnel as it would over any ssh host.

What would refute it: herdr failing to attach, hanging or reporting a transport error; the pane list not appearing; a new listener in the `ss -ltn` delta; or setup beyond the single `ProxyCommand` line.

- Anchor: docs/feature/operator-tcp-tunnel/feature-delta.md US-OTT-2 acceptance criteria ("`herdr --remote` attach is captured as an EDD expectation on a real image (D10); not a CI test")
- Anchor: docs/feature/operator-tcp-tunnel/feature-delta.md K6; D10 (locked decisions)
- Anchor: docs/product/architecture/adr-0372-the-operator-tunnel-is-a-stdio-only-verb-one-connection-per-process.md
- Anchor: docs/product/journeys/tunnel-into-a-vm-service.yaml step 4

## Verification

Substrate: native bare-metal KVM host, Linux 7.0, `cargo xtask metal run --exclusive -- env KEY=VALUE ... verification/harness/run-expectation.sh E21`. **Prerequisite (not yet satisfied):** a bring-your-own guest image with both herdr and sshd; the image factory (#259) that would produce one does not exist, and the herdr client must be installed on the capture host. If the image cannot be provided, the capture stops and the status stays `pending`; the expectation is not narrated or published around. Records SHA, dirty state, `uname -r`, herdr and image versions, verbatim attach output and the `ss -ltn` samples. No `overdrive-*` crate is linked.

## Evidence

Authoritative run: `evidence/run-20261201T162430Z/` (`capture.log` holds every attempt). Captured 2026-12-01 on the native-metal host (`uname -r` 7.0.0-38-generic, `systemd-detect-virt` = `none`, substrate `native`), source SHA `22d9a8f52f8259ff73a34faa9cb372c720972d49`. The tracked tree was clean; the only working-tree changes were the untracked capture files themselves (`runner.sh`, `execution-substrate`, `evidence/`, `verification/harness/ssh-guest-image/`, `verification/harness/tunnel-capture-lib.sh`; see `evidence/dirty-status.txt`). Built `target/debug/overdrive` sha256 `dce8b248fcc4f6d17f43784d282c0d80fd4660805b3e142e085ce4ca4649a251`. Command: `cargo xtask metal run --exclusive -- env OVERDRIVE_BPF_NATIVE=1 verification/harness/run-expectation.sh <ID>`. Guest `uname -r` is `7.0.0-38-generic` (the guest boots the host kernel image).

**Guest image** (built by `verification/harness/ssh-guest-image/prepare.sh`, bring-your-own per #259's absence): the service-kind VM bundle's private kernel/rootfs with the production `overdrive-init` as `/sbin/init`, grown to 3 GiB, with Alpine minirootfs 3.24.4 (sha256 `cdaa38cb...3012`) and `openssh-server`/`openssh-client`/`openssh-sftp-server` 10.3_p1-r2 unpacked over it, host keys generated at build time, root login by a per-run ed25519 key (password login off), herdr v0.9.5 (static, sha256 `14d9e8bc...929d`) at `/usr/local/bin/herdr`. The Service runs `/bin/sh /opt/overdrive/ssh-box-start.sh` (mounts devpts, `exec sshd -D -e`) and declares TCP/22. The ssh client is the host's stock `OpenSSH_10.2p1`.

**Harness deviations to read with the evidence.** (1) The ssh config file holds exactly one `Host <name>` / `ProxyCommand overdrive tunnel <name> 22` stanza per Service name used; identity file, `known_hosts` and `StrictHostKeyChecking=yes` are passed as `-i`/`-o` flags because the capture runs as root on a shared box whose `/root/.ssh` must not be touched. (2) `overdrive` on the ProxyCommand's `PATH` is a thin bash wrapper that runs the built binary with stdio untouched, forwards HUP/TERM, and appends the tunnel's own exit status to `tunnel-exits.log`; `pgrep` therefore shows two processes (wrapper + binary) per tunnel. (3) `ss -ltn` lists the node's own `serve` listeners (127.0.0.1:7644 and two ephemeral loopback ports), present in all samples.

herdr is the upstream static release v0.9.5 (`herdr --version` -> `herdr 0.9.5` on both the capture host and in the guest). The guest image was built as above with herdr at `/usr/local/bin/herdr`; the capture host runs the same binary under a private `HOME`, whose `~/.ssh/config` holds the single ProxyCommand stanza (herdr includes it in its own temporary ssh config). Because herdr draws a full-screen UI and queries the terminal, it runs inside a detached `tmux` 3.6 session (140x40) and the rendered pane is recorded with `capture-pane`.

**Earlier attempts, kept (`run-20261201T133849Z`, `run-20261201T150845Z`, `run-20261201T152314Z`):** (1) the stanza was not visible to herdr (`ssh: Could not resolve hostname herdr-box`); (2) a pty of size 0x0 (`terminal reported a zero-sized grid`); (3) herdr's colour queries went unanswered on a bare pty and the attach hung until `timeout` (status 124). All three are harness/setup faults before or around the attach, not tunnel behaviour.

**Result.** herdr connected to the guest through the tunnel and drew the remote server's UI (`herdr-pane-final-attached.txt`: `spaces` sidebar with workspace `1`, the remote pane `~ #`, herdr's welcome dialog); after dismissing first-run dialogs a command typed into the attached pane ran in the guest shell (`herdr-pane-guest-command.txt`: `~ # uname -r` / `7.0.0-38-generic`; the same file shows `~ #` is the guest's root prompt). `ps` in the guest during the attach lists `/usr/local/bin/herdr server`. `herdr` exited with `HERDR-EXIT=0` after the detach key. `ss -ltn` before, during and after: `RESULT ss-ltn: before, during and after are byte-identical`. No setup beyond the one `ProxyCommand` stanza was added to the ssh config.

Limits of this capture: the multi-line command `cat /etc/alpine-release /etc/ssh/banner; uname -r` typed into the pane was partly swallowed by herdr's first-run settings dialog, so only the `uname -r` output is visible; the guest identity rests on the prompt, the guest `ps` listing and the sshd banner printed at connect.

### Different-fox review

- **Date:** 2026-12-01. **Reviewer:** independent nw reviewer (not the capturing agent). **Verdict:** SATISFIED (status `satisfied`).
- **Findings:** herdr v0.9.5 attached through the tunnel; a command typed in the pane ran in the guest (`herdr-pane-guest-command.txt`); guest `ps` shows `herdr remote-client-bridge` and `herdr server`; one tunnel process; `ss -ltn` identical before, during and after; `HERDR-EXIT=0`.
- **Wording correction:** what the capture displays is one workspace and one remote pane, not a pane list of several panes.
- Authored Expectation text and raw evidence are unchanged.
