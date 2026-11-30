# E19 — OpenSSH reaches a shell in a VM Service through `ProxyCommand overdrive tunnel`, creating nothing public, and every refusal says why

**Surface:** E (end-to-end through a real deployment), with O (operator CLI stderr and exit status) and D (kernel-observable listener set) · **KPI:** K1, K4, K5 (feature delta) · **Status:** `pending` · **Different-fox review:** not yet

<!-- Status rationale: authored at DISTILL, before any implementation evidence exists. No evidence is captured. Neither the authoring nor the implementing agent may set `satisfied`; a different reviewer judges the captured text. -->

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
- Anchor: docs/product/architecture/adr-0364-the-operator-tunnel-is-a-stdio-only-verb-one-connection-per-process.md
- Anchor: docs/product/architecture/adr-0365-the-tunnel-is-one-http1-upgrade-answered-101-only-after-the-guest-dial-paired.md
- Anchor: docs/product/architecture/adr-0370-any-declared-tcp-listener-of-a-vm-service-is-tunnelable-and-the-spec-gains-no-field.md
- Anchor: docs/product/journeys/tunnel-into-a-vm-service.yaml steps 1-3

## Verification

Substrate: native bare-metal KVM host, Linux 7.0, run with `cargo xtask metal run --exclusive -- env KEY=VALUE ... verification/harness/run-expectation.sh E19` (`.claude/rules/testing.md` § "Native-metal expectation captures run with `--exclusive`"). Prerequisite: a bring-your-own guest image with sshd and a login account (and a second Running VM Service without sshd, plus a process Service, for the refusal cases); the image factory (#259) does not exist yet. The capture drives the built `overdrive` binary and the stock OpenSSH client only; it links no `overdrive-*` crate. It records SHA, dirty state, `uname -r` of host and guest, verbatim terminal output, the three `ss -ltn` samples and each refusal's stderr and status. One point-in-time run with one happy case and five contrasting refusals, not a cohort. The in-process protocol, refusal-table and single-process-per-connection contracts are held by the test tiers.

## Evidence

Not captured. This README is the authored expectation only; no runner, no execution-substrate file and no evidence exist yet.
