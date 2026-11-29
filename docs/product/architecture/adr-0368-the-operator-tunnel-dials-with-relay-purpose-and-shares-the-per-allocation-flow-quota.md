# ADR-0368 — The operator tunnel dials with the relay purpose and shares the per-allocation flow quota

## Status

**Accepted** (2026-11-29, feature `operator-tcp-tunnel`, decision DD-5; approved by the user 2026-11-29).

## Context

A dial's purpose decides only whether it counts against the allocation's flow quota (`DialPurpose`, ADR-0187): `Relay` takes a node slot and an allocation quota place (4,096 per allocation); `Probe` takes a node slot and is exempt, bounded by at most eight dials per allocation. A tunnel carries an operator's connection and is unbounded in count.

## Decision

The tunnel dials as `Relay`: it takes a node flow slot and a place in its allocation's relay quota, shared with mesh clients. No new purpose variant and no new quota.

## Alternatives considered

- **`Probe`.** The exemption is sized for at most eight probe dials per allocation; borrowing it lets operator sessions bypass the quota. Rejected.
- **A new `DialPurpose` variant with its own quota.** Isolates operators from mesh load. Changes a pinned enum, adds a quota constant and an owner counter for a population (an operator's few sessions) that cannot approach 4,096. Rejected as unneeded.

## Consequences

- A flood of mesh clients to one VM can make an operator tunnel to it answer `Capacity` (refused before `101`), and tunnels count toward the same allocation's quota.
- No change to `DialPurpose` or the owner's accounting.
