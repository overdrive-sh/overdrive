# E22 — an open tunnel ends with a classified one-line cause and nothing left behind, and a tunnel after `workload restart` lands on the new instance

**Surface:** E (end-to-end through a real deployment), with O and R (control-plane convergence) · **KPI:** K3, K5, K7 (feature delta) · **Status:** `pending` · **Different-fox review:** not yet

<!-- Status rationale: authored before any implementation evidence exists. Do not set `satisfied` from the authoring or implementing agent. -->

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
- Anchor: docs/product/architecture/adr-0371-a-tunnel-supervisor-owns-every-live-tunnel-session-and-serve-shutdown-cancels-it-first.md
- Anchor: docs/product/architecture/adr-0369-the-tunnel-dials-an-allocation-not-an-address-and-selects-a-running-instance-deterministically.md
- Anchor: docs/product/architecture/adr-0366-after-the-upgrade-the-tunnel-carries-length-framed-data-half-close-and-end-with-a-cause.md
- Anchor: docs/product/journeys/tunnel-into-a-vm-service.yaml step 5

## Verification

Substrate: native bare-metal KVM host, Linux 7.0, `cargo xtask metal run --exclusive -- env KEY=VALUE ... verification/harness/run-expectation.sh E22`. Prerequisite: the E19 guest image with sshd and a passwordless `poweroff` for the login account. The capture needs control of `serve`'s lifecycle (the runner starts and restarts its own `serve`, with teardown on every exit path) and records SHA, dirty state, `uname -r`, verbatim stderr and statuses, timestamps for trigger and exit, `ps` output, and both `boot_id` values. Evidence is append-only within the run (`.claude/rules/testing.md` § "Diagnostic history"). No `overdrive-*` crate is linked.

## Evidence

Not captured. This README is the authored expectation only.
