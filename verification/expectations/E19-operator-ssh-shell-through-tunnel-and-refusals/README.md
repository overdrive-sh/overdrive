# E19 — OpenSSH reaches a shell in a VM Service through `ProxyCommand overdrive tunnel`, creating nothing public, and every refusal says why

**Surface:** E (end-to-end through a real deployment), with O (operator CLI stderr and exit status) and D (kernel-observable listener set) · **KPI:** K1, K4, K5 (feature delta) · **Status:** `partial` (sub-claims not demonstrated as authored: tunnel process exit 0 after shell `exit` (rc=129 in that session; rc=0 only in the separate no-HUP run), edge cases "stdin EOF alone does not end a live tunnel" and "no retained record" not captured) · **Different-fox review:** done, 2026-12-01 (see below)

<!-- Status rationale: evidence captured 2026-12-01 by the implementing session; status set after independent different-fox review on 2026-12-01 (partial (sub-claims not demonstrated as authored: tunnel process exit 0 after shell exit (rc=129 in that session; rc=0 only in the separate no-HUP run), edge cases "stdin EOF alone does not end a live tunnel" and "no retained record" not captured)). -->

## Expectation

Ana Moreno deploys `herdr-box`, a VM Service whose guest image runs sshd and which declares a TCP listener on 22, with `overdrive serve` and `overdrive deploy herdr-box.toml` on the metal host. Her ssh config holds one added stanza and nothing else:

```
Host herdr-box
  ProxyCommand overdrive tunnel herdr-box 22
```

On the delivered product, one recorded run shows, with the real OpenSSH client:

1. **A shell.** `ssh herdr-box` prints the sshd banner and a shell prompt; `uname -r` returns the guest kernel string; `exit` ends ssh with status 0 and the `overdrive tunnel` process exits 0 with no diagnostic.
2. **Nothing public.** `ss -ltn` on the node, sampled before the session, during it and after it, is identical across the three samples (K4). The capture adds no rule, route, listener or map; the only setup is the one `ProxyCommand` line.
3. **stdout is tunnel bytes only.** Run on its own with stdin closed, a refused `overdrive tunnel` prints nothing on stdout and exactly one line on stderr, prefixed `overdrive tunnel: `.
4. **Each refusal names its cause and next step, and the causes are distinct** (K5). Captured verbatim, each with exit status, from the same node:
   - an unknown service name (stderr names the declared services);
   - a port the Service does not declare (stderr names the declared ports);
   - a non-VM workload (stderr says tunnels need a VM Service);
   - a stopped Service (stderr names `overdrive workload restart herdr-box`);
   - a Running guest whose sshd is not listening yet or a declared port nothing accepts on (stderr says the guest refused, distinct from the others).
   All five exit non-zero, and no two messages are the same text.

Edge cases and non-effects the reader should see held: the refused invocations leave no process, listener or retained record; a stdin EOF alone does not end a live tunnel (ssh closing it does); the node's workload states are unchanged by any refusal.

What would refute it: any new entry in the `ss -ltn` delta; a banner or prompt that does not appear; a non-zero exit on a clean `exit`; any byte on stdout from a refused invocation; two refusals with identical text; a refusal that does not name a cause; a refusal exiting 0; or evidence that the capture installed a rule, route, listener or map that production does not.

- Anchor: docs/feature/operator-tcp-tunnel/feature-delta.md US-OTT-1 acceptance criteria (shell over ProxyCommand; stdout only tunnel bytes; listening set unchanged; three distinguishable refusal causes), US-OTT-4 (undeclared port, non-VM refusal)
- Anchor: docs/feature/operator-tcp-tunnel/feature-delta.md K1, K4, K5 (outcome KPIs); DD-1, DD-2, DD-7; C1 (CLI surface) and C2 (refusal table)
- Anchor: docs/product/architecture/adr-0372-the-operator-tunnel-is-a-stdio-only-verb-one-connection-per-process.md
- Anchor: docs/product/architecture/adr-0373-the-tunnel-is-one-http1-upgrade-answered-101-only-after-the-guest-dial-paired.md
- Anchor: docs/product/architecture/adr-0378-any-declared-tcp-listener-of-a-vm-service-is-tunnelable-and-the-spec-gains-no-field.md
- Anchor: docs/product/journeys/tunnel-into-a-vm-service.yaml steps 1-3

## Verification

Substrate: native bare-metal KVM host, Linux 7.0, run with `cargo xtask metal run --exclusive -- env KEY=VALUE ... verification/harness/run-expectation.sh E19` (`.claude/rules/testing.md` § "Native-metal expectation captures run with `--exclusive`"). Prerequisite: a bring-your-own guest image with sshd and a login account (and a second Running VM Service without sshd, plus a process Service, for the refusal cases); the image factory (#259) does not exist yet. The capture drives the built `overdrive` binary and the stock OpenSSH client only; it links no `overdrive-*` crate. It records SHA, dirty state, `uname -r` of host and guest, verbatim terminal output, the three `ss -ltn` samples and each refusal's stderr and status. One point-in-time run with one happy case and five contrasting refusals, not a cohort. The in-process protocol, refusal-table and single-process-per-connection contracts are held by the test tiers.

## Evidence

Evidence for the claims below is under `evidence/`. **Authoritative run: `run-20261201T172151Z/`** (capture log `capture.log`, append-only, which also holds the earlier valid runs `run-20261201T145742Z/` and `run-20261201T153147Z/`; the harness's per-run summary files for the earlier run are kept as `prev-20261201T153147Z-*`). Captured 2026-12-01T17:21Z on the native-metal host (`uname -r` 7.0.0-38-generic, `systemd-detect-virt` = `none`, substrate `native`), source SHA `a874dbfa611ed8767e65b997f5918f9909a9a5e0`. The tracked tree carried only uncommitted edits to the E19-E22 READMEs and `INDEX.md` (verification text, not product code); the other working-tree changes were untracked capture files (`runner.sh`, `execution-substrate`, `evidence/`, `verification/harness/ssh-guest-image/`, `verification/harness/tunnel-capture-lib.sh`; see `evidence/dirty-status.txt`). `a874dbfa6` differs from `2c230087e` (the refusal-message fix) only in `tunnel_harness.rs`, an acceptance-test support file; the product code is that of `2c230087e`. Built `target/debug/overdrive` sha256 `c951c20fad794bb74c4477fab9ab5d4e9d0cd74e0e7085b34c39317f224cdaf6`. Command: `cargo xtask metal run --exclusive -- env OVERDRIVE_BPF_NATIVE=1 verification/harness/run-expectation.sh E19`, wrapped as `bash -c 'env OVERDRIVE_BPF_NATIVE=1 verification/harness/run-expectation.sh E19; <copy evidence/ to a directory outside the checkout>'` so that another worktree's source sync, which deletes unknown files in the shared remote tree, could not remove the run before it was retrieved; the harness invocation itself is unchanged. Guest `uname -r` is `7.0.0-38-generic` (the guest boots the host kernel image).

**Supersedes the capture of `run-20261201T153147Z` (SHA `22d9a8f52`).** That run predates commit `2c230087e`, which changed two refusal messages: the undeclared-port refusal printed `declared ports: [ListenPort(22)]` and the unknown-service refusal printed the intent key (`workloads/herdr-nope`). Both now print what the operator typed (below). Everything else in that run (shell, the three `ss -ltn` samples, the other three refusals) reproduced unchanged in this run. Three further runs started in between (`run-20261201T165604Z`, `run-20261201T170412Z`, `run-20261201T171118Z`; metal run ids `13f0da85cb0857992bef9013`, `47714952e1143303da4bad75`, `3994bece98c358e699b2e188`) completed with the same results but their files were deleted from the box by a concurrent source sync before they could be pulled; only their retained stdout survives (`evidence/lost-run-<id>-stdout.log`), and they are not cited as evidence.

**Guest image** (built by `verification/harness/ssh-guest-image/prepare.sh`, bring-your-own per #259's absence): the service-kind VM bundle's private kernel/rootfs with the production `overdrive-init` as `/sbin/init`, grown to 3 GiB, with Alpine minirootfs 3.24.4 (sha256 `cdaa38cb...3012`) and `openssh-server`/`openssh-client`/`openssh-sftp-server` 10.3_p1-r2 unpacked over it, host keys generated at build time, root login by a per-run ed25519 key (password login off), herdr v0.9.5 (static, sha256 `14d9e8bc...929d`) at `/usr/local/bin/herdr`. The Service runs `/bin/sh /opt/overdrive/ssh-box-start.sh` (mounts devpts, `exec sshd -D -e`) and declares TCP/22. The ssh client is the host's stock `OpenSSH_10.2p1`.

**Harness deviations to read with the evidence.** (1) The ssh config file holds exactly one `Host <name>` / `ProxyCommand overdrive tunnel <name> 22` stanza per Service name used; identity file, `known_hosts` and `StrictHostKeyChecking=yes` are passed as `-i`/`-o` flags because the capture runs as root on a shared box whose `/root/.ssh` must not be touched. (2) `overdrive` on the ProxyCommand's `PATH` is a thin bash wrapper that runs the built binary with stdio untouched, forwards HUP/TERM, and appends the tunnel's own exit status to `tunnel-exits.log`; `pgrep` therefore shows two processes (wrapper + binary) per tunnel. (3) `ss -ltn` lists the node's own `serve` listeners (127.0.0.1:7644 and two ephemeral loopback ports), present in all samples.

**Claim 1 and 2: a shell, and nothing public.** Typescript of the real `ssh -tt herdr-box` (`run-20261201T172151Z/session-happy.typescript`), sshd banner first, then a prompt in the guest:

```
herdr-box: overdrive VM guest, sshd reached through the operator tunnel
(none):~# uname -r
7.0.0-38-generic
(none):~# echo SESSION-LIVE-MARKER
SESSION-LIVE-MARKER
(none):~# exit
Connection to herdr-box closed.
```

ssh exit status `0` (`session-happy.exit`, `COMMAND_EXIT_CODE="0"`); no `overdrive tunnel:` line appeared in the session. `ss -ltn` was sampled before, during (shell open, `pgrep` showing the tunnel) and after: `RESULT ss-ltn: before, during and after are byte-identical` (`ss-ltn-before.txt`, `ss-ltn-during.txt`, `ss-ltn-after.txt`; also identical after the five refusals, `RESULT ss-ltn after refusals: identical to before`). The sample, identical in all three files:

```
LISTEN 0      4096         0.0.0.0:22         0.0.0.0:*
LISTEN 0      16         127.0.0.1:43055      0.0.0.0:*
LISTEN 0      16         127.0.0.1:33233      0.0.0.0:*
LISTEN 0      128        127.0.0.1:7644       0.0.0.0:*
LISTEN 0      4096      127.0.0.54:53         0.0.0.0:*
LISTEN 0      4096   127.0.0.53%lo:53         0.0.0.0:*
LISTEN 0      128       100.95.0.1:53         0.0.0.0:*
LISTEN 0      4096            [::]:22            [::]:*
```

`pgrep` for tunnel processes after the session: `none`.

**The tunnel's own exit status.** ssh ends a ProxyCommand with a signal: in the ordinary run the tunnel's recorded status is `rc=129` (SIGHUP delivered by ssh at its exit; `tunnel-exits.log`). To observe the tunnel's exit by itself, one extra run set `TUNNEL_SHIM_NO_FORWARD=1` (the wrapper then ignores HUP/TERM) around `ssh herdr-box 'echo NATURAL-END-OK'`: ssh printed `NATURAL-END-OK`, ssh status `0`, and the tunnel logged `tunnel-exit ... argv=tunnel herdr-box 22 rc=0` with no stderr line and no leftover process.

**Claim 3 and 4: refusals** (each `overdrive tunnel <workload> <port> </dev/null`, stdout 0 bytes, exactly one stderr line carrying the `overdrive tunnel: ` prefix, exit status 1, from the same node; `run-20261201T172151Z/refusal-*.stderr`):

| case | stderr (verbatim) |
|---|---|
| unknown service | `overdrive tunnel: herdr-nope: no such workload; declared workloads: herdr-box, herdr-job, herdr-parked, herdr-silent` |
| undeclared port | `overdrive tunnel: port is not a declared TCP listener; declared ports: 22` |
| non-VM workload (a VM Job) | `overdrive tunnel: tunnels need a VM Service` |
| stopped Service | `overdrive tunnel: no Running instance of `herdr-parked` on this node; states observed: [Terminated]; run `overdrive workload restart herdr-parked`` |
| Running guest refusing (Service `herdr-silent` declares 22 and 2222; sshd listens on 22 only; port 2222) | `overdrive tunnel: the guest refused the connection` |

`RESULT refusal distinctness: 5 distinct stderr texts of 5`. After the refusals no tunnel process existed and `describe` for every workload was unchanged (`describe-*-after.txt`). At the end of the run `serve` was stopped, no `cloud-hypervisor` or `overdrive tunnel` process remained, and the host's `ss -ltn` was back to its baseline. The "sshd not listening yet" variant of the last row was not separately captured; the declared-port-with-no-listener variant is.

**Observation for the reviewer (not a refutation).** The two messages the earlier run flagged for implementation detail (a Rust Debug rendering of the declared ports, and the intent key `workloads/herdr-nope` in place of the bare name) are corrected in this run; neither appears now. Status set after the different-fox review below.

### Different-fox review

- **Date:** 2026-12-01. **Reviewer:** independent nw reviewer (not the capturing agent). **Verdict:** PARTIALLY SATISFIED (status `partial`).
- **Held:** sub-claims 1 (shell, banner, `uname -r`, ssh exit 0), 2 (`ss -ltn` identical before, during, after; `ss-ltn-before/during/after.txt`) and 4 (five refusals, 5 distinct stderr texts, exit 1; `RESULT refusal distinctness: 5 distinct stderr texts of 5`), plus 3 (refused tunnel with stdin closed prints nothing on stdout, one `overdrive tunnel: ` stderr line).
- **Not as authored:** the expectation says the `overdrive tunnel` process exits 0 after the shell `exit`. In the `exit` session OpenSSH hangs up its ProxyCommand and the tunnel logs `rc=129` (`tunnel-exits.log` line 1). The tunnel's exit 0 is shown only by the separate no-HUP natural-end run (`tunnel-exits.log` line 3, `rc=0`), which is not the `exit` session.
- **Not captured:** the edge case "a stdin EOF alone does not end a live tunnel" and the edge case "no retained record".
- Authored Expectation text and raw evidence are unchanged.
