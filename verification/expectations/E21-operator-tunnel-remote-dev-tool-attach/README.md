# E21 — `herdr --remote herdr-box` attaches to the dev box through the tunnel

**Surface:** E (end-to-end through a real deployment) · **KPI:** K6 (feature delta) · **Status:** `pending` · **Different-fox review:** not yet

<!-- Status rationale: authored before any implementation evidence exists and blocked on a prerequisite image; stays `pending` until a different reviewer judges captured evidence. -->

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

Not captured. This README is the authored expectation only.
