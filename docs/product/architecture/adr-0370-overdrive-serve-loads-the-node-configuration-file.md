# ADR-0370 — `overdrive serve` loads the node configuration file named by `--node-config`

## Status

**Accepted (user rulings ND-9 and ND-10, 2026-11-29)** (GH #327, folded into the nested-virtualization-for-vm-workloads feature as slice 0; this feature closes #327). The user ruled that the
node's nested declaration lives in the node configuration file, not in a `serve` flag, that `serve` loads that file with a file-path flag and no per-setting flag, and that `[node] id` is the node's id. Exact
contract (flag, sections, parsers, loader, refusal text, node id):
[`feature-delta.md`](../../feature/nested-virtualization-for-vm-workloads/feature-delta.md) § "Node configuration file".

## Context

ADR-0025 (`[node]`), ADR-0049 (`[dataplane]`, `[dataplane.vip_allocator]`) and ADR-0218 (`[vsock]`) define sections of an operator-supplied node configuration, and parsers
exist for `[dataplane]` and `[dataplane.vip_allocator]`. No production path loads the file: `overdrive serve` boots on `ServerConfig::new()` defaults and the parsers are reached
only from tests, so the sections and their validation refusals are unreachable. ADR-0025 placed `[node]` in the operator config TOML, in the same file as the trust triple
(`<config_dir>/.overdrive/config`), keeping `[node]` operator-managed there: `serve` writes the triple and never `[node]`. The node's id is today the hard-coded `"local"` in `run_server`, while the node-health row falls back to the host's hostname, so one boot uses two ids.

## Decision

**`overdrive serve` reads one operator-owned node configuration file, named by `--node-config <PATH>`, and applies `[node]`, `[dataplane]` (with `[dataplane.vip_allocator]`) and `[vsock]` through section
parsers, refusing boot, before any boot effect, on a malformed section or on a named file that cannot be read.** Without the flag `serve` reads no file and boots on defaults; the appliance image's unit passes the flag. The file is read once at boot; a change
takes effect at the next start. The file is the only operator source of every value it sets: the `serve` vsock-port argument is removed. `[node] id` is the node's one id, defaulting to `local`; it replaces both the hard-coded literal and the hostname fallback.

This moves the node sections out of the trust-triple file ADR-0025 named, into a separate file chosen by the flag. The reason is the flag and the image, not a conflict in ADR-0025: the user ruled a file-path flag, and the appliance image ships one node file at a path of its own, independent of the operator's `config_dir`, read by one loader for all three sections. ADR-0025 stays right that `serve` never writes `[node]`; that now holds of the node file.

## Alternatives considered

- **A flag per setting (`--vsock-beacon-port`, `--nested-virtualization`, …).** Rejected by the user: it scales one flag per knob and splits the node's configuration across two surfaces.
- **Keep `ServeArgs.vsock_ports` beside the file.** Rejected: two sources for one value (single-cut greenfield).
- **Keep `[node]` in the operator trust-triple file (ADR-0025).** Rejected: the image would have to write into a per-operator directory that `serve` also writes, and the loader would parse a file for one section while two others live elsewhere.
- **Read a default path such as `/etc/overdrive/node.toml` when no flag is given.** Rejected: an implicit second way to name the file; the image's unit passes the flag.
- **Environment variables.** Rejected: the appliance image ships a file; variables add a third surface with no validation owner.
- **Keep the hostname fallback for the node id.** Rejected by the user (ND-10): one source, default `local`.

## Consequences

- Closes GH #327. The `[node]`, `[dataplane]` and `[vsock]` settings and their validation refusals become reachable on the production path.
- ADR-0025 §§ 1 and 5 are amended (dated note there).
- `serve` tests that need kernel-assigned vsock ports pass a node file with `[vsock]` ports `0`.
- The appliance image ships the node file and the flag (ADR-0068 § 8 for the nested declaration).
