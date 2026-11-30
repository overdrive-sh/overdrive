# ADR-0377 — The tunnel dials an allocation, not an address, and selects a running instance deterministically

## Status

**Accepted** (2026-11-29, feature `operator-tcp-tunnel`, decision DD-6; approved by the user 2026-11-29). Interface contract: feature-delta C4 (`GuestAllocationDial`) and C5 (selection). Evidence: spike V4 (`docs/feature/operator-tcp-tunnel/spike/findings-release.md`).

## Context

The existing by-address `dial` locks the owner state to find the CID by `workload_addr` and check its phase and declared port, drops the lock, then re-locks for quiescence, session, quota and slot admission without re-checking the phase, the ports or the entry's allocation (`crates/overdrive-control-plane/src/guest_network/dial.rs:60-80`); this feature removes that shape, so `dial` and `dial_allocation` each resolve, check and admit under one lock acquisition (feature-delta DD-9). A handler that reads a Running observation row and then dials its address adds a second gap: if that allocation is replaced and the address is leased to another workload in the gap, the tunnel reaches the wrong VM (requirement D8). The owner's lease entry already records the allocation. The pool's next-fit cursor makes quick reuse of a released address unlikely, but the protection is cursor distance, not an ownership check; the measured floor is in `docs/feature/operator-tcp-tunnel/spike/findings-release.md`. `GuestStreamDial` has many implementers, including test doubles.

## Decision

A new narrow driving port, implemented by the guest-flow owner, dials a declared TCP port of an **allocation**: the owner resolves that allocation's own lease and address inside its serialized admission. The handler selects the allocation from observation rows with a pure, deterministic rule (feature-delta C5); an optional operator pin names one. A row is a hint; the owner decides whether the allocation serves. One dial attempt per request, no retry or re-selection.

The same port exposes, keyed by allocation, the owner's fact that the allocation's lease is no longer Active, as a readable and awaitable watch (`watch_lease`, feature-delta C4). It is a projection of the existing lease phase with a change wake, monotone per allocation, reads ended at once for an already non-Active, absent or unbound case, and wakes with no stream call pending. The tunnel's end cause for an allocation ending comes from it (ADR-0374). Approved by the user 2026-11-30 (DD-10).

Severity: defence-in-depth. The by-allocation dial makes the wrong-instance dial unrepresentable at the cost of one narrow port, two implementations plus `OwnerDial`, and shared admission code.

## Alternatives considered

- **Dial by the row's address with no re-check (existing `GuestStreamDial`).** Adds no port and no implementer. Exposure: a stale address reaches another allocation only after many intervening guest admissions on the node (measured floor in the V4 findings), with the owner's by-address lookup (read in source, not run) connecting to whoever holds the address. It leaves requirement D8 ("never the wrong guest") probabilistic rather than guaranteed. Rejected: the correct closure is small and the exposure is a state the design can make unreachable.
- **Dial by the row's address, re-check afterwards.** The re-check needs an owner accessor that does not exist, is still two steps, and a guard after the effect is a repair loop. Rejected.
- **Rely on the next-fit cursor so reuse is practically impossible.** This is the by-address alternative above stated as a guarantee: the cursor distance is a measured floor, not an ownership check. Rejected as a guarantee.
- **Add the by-allocation method to `GuestStreamDial`.** Forces every implementer and test double (owner, sim, dataplane doubles) to implement a method their callers never use. Rejected in favour of a separate port.
- **Put the allocation-ended signal on `GuestStream` only (a stream-scoped `ended()`).** A stream is a handle on one connection; the fact is about the allocation and must outlive and precede the stream, including a handler's refusal path and the watch taken before the dial. Rejected in favour of the port keyed by allocation.
- **Wait and retry inside the verb until an instance is Running.** ProxyCommand has no UI; a clear exit is better than a hang. Rejected.

## Consequences

- The wrong-instance state is unreachable: a retired allocation answers `NotServing`, surfaced as a typed retryable refusal.
- `leg-S` and the probe runner are unchanged and keep dialling by address (they hold no allocation).
- The implementers listed in the feature-delta contract C4 carry the new port; the owner's admission code is shared with `dial`.
- Accepted ripple cost: every implementer of the new port and every `AppState` construction site is touched (the fixture constructor default-composes an unbound dial).
- With several Running instances the newest is chosen; `--alloc` pins another.
