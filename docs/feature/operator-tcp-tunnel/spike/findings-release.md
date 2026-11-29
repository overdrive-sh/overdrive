# Findings — guest address re-lease between row read and dial (V4)

- Probe: `spike-scratch/operator-tunnel-release/`. The pool operations are `pub(crate)`, so `run.sh` extracts the unedited production pool source into the probe crate and drives it in production order.
- Metal run `52f9d0c1642f12c553526f9d`, HEAD `1983e5d4d`, kernel `7.0.0-38-generic`. Log: `spike-scratch/operator-tunnel-release/evidence/run-52f9d0c1642f12c553526f9d.log`.

## Production ordering (source)

On stop the action shim retires the lease, releases it once the cgroup scope is gone, then writes the Terminated row (`action_shim/mod.rs:3187-3191`, `:1427-1435`, `:3259`). A reader that saw the Running row can therefore hold an address whose lease is already released.

## Verdict: REACHABLE in principle, only after ≥ ~49,150 intervening assignments

The pool is next-fit over a fixed /16: 65,533 usable offsets, cap 16,384. A released address comes back only when the cursor wraps to it. A restart takes a new allocation id and a new offset.

```
E1 RESULT: 100.95.0.2 re-leased on assign #65533 after release (no other leases held)
E2 RESULT: parked=16382 long-lived leases; 100.95.0.2 re-leased on assign #49151 after release
E2 analytic floor: usable offsets 65533 - victim 1 - (cap-1) held = 49149
E3 same id re-assigned after release: 100.95.0.2 -> 100.95.0.3
E4 65533 assign+retire+release cycles in 17.179596ms
```

## Forced artificially

The handler read and the dial are modelled (the stale reader remembers `(alloc, address)`), and the owner's lookup is stood in for by the pool snapshot, so "the by-address dial would reach the new allocation" rests on reading the owner's source, not a run. The churn runs back-to-back, far faster than VM launches.

## Design implication for DD-6

The pool's protection is cursor distance, not an ownership check. Dial-by-allocation is the correct closure (it makes the wrong-instance dial unrepresentable), but at defence-in-depth severity. The cheaper by-address dial is defensible only with a documented exposure: a stale address reaches another allocation after at least ~49,150 intervening guest admissions on the node.

**Gate:** keep DD-6, recorded as defence-in-depth; the user chooses.
