# ADR-0370 — `overdrive serve` loads the node configuration file named by `--node-config`

## Status

**Accepted (user ruling ND-9, 2026-11-29)** (GH #327, folded into the nested-virtualization-for-vm-workloads feature as slice 0; this feature closes #327). The user ruled that the
node's nested declaration lives in the node configuration file, not in a `serve` flag, and that `serve` loads that file, with a file-path flag and no per-setting flag. Exact
contract (flag, default location, sections, refusal text):
[`feature-delta.md`](../../feature/nested-virtualization-for-vm-workloads/feature-delta.md) § "Node configuration file".

## Context

ADR-0025 (`[node]`), ADR-0049 (`[dataplane]`, `[dataplane.vip_allocator]`) and ADR-0218 (`[vsock]`) define sections of an operator-supplied node configuration, and parsers
exist for `[dataplane]` and `[dataplane.vip_allocator]`. No production path loads the file: `overdrive serve` boots on `ServerConfig::new()` defaults and the parsers are reached
only from tests, so the sections and their validation refusals are unreachable. ADR-0025 placed `[node]` inside the operator config TOML, which `serve` writes as the operator
trust triple (`<config_dir>/.overdrive/config`); a file the server writes cannot also be operator-owned and never rewritten.

## Decision

**`overdrive serve` reads one operator-owned node configuration file and applies `[node]`, `[dataplane]` (with `[dataplane.vip_allocator]`) and `[vsock]` through section
parsers, refusing boot, before any boot effect, on a malformed section or on a named file that cannot be read.** The file is named by `--node-config <PATH>`; without the flag
the binary reads `/etc/overdrive/node.toml` if it exists and otherwise boots on defaults. The file is separate from the operator trust triple. It is read once at boot; a change
takes effect at the next start. The file is the only operator source of every value it sets: the `serve` vsock-port argument is removed.

## Alternatives considered

- **A flag per setting (`--vsock-beacon-port`, `--nested-virtualization`, …).** Rejected by the user: it scales one flag per knob and splits the node's configuration across two surfaces.
- **Keep `ServeArgs.vsock_ports` beside the file.** Rejected: two sources for one value (single-cut greenfield).
- **Put the node sections in the operator trust-triple file.** Rejected: `serve` writes that file, so it cannot be operator-owned and read-only to the server (ADR-0025's own rule).
- **Environment variables.** Rejected: the appliance image ships a file; variables add a third surface with no validation owner.

## Consequences

- Closes GH #327. The `[node]`, `[dataplane]` and `[vsock]` settings and their validation refusals become reachable on the production path.
- Two section parsers are added beside the existing ones (`[node]`, `[vsock]`); the existing parsers are reused unchanged.
- `serve` tests that need kernel-assigned vsock ports pass a node file with `[vsock]` ports `0`.
- The appliance image ships the node file (ADR-0068 § 8 for the nested declaration).
