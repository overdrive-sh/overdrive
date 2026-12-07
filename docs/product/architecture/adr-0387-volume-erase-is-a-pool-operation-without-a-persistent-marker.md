# ADR-0387: Volume erase is one pool operation, with no persistent `reclaiming` marker

## Status

Accepted (2026-12-06, user approval of DD-7). DESIGN of `workload-deletion`, GH #211, #396; R2, D6, D14. Closes DISCUSS OQ7. Deviates from the literal text of entry contract E2 ("mark the volume `reclaiming` before erasing"); the deviation is approved.

## Context

A deleted workload's volume must be erased on request (`--volumes`) before its extents are reused, must not be attached half-erased, and the workload must leave Deleting only after the node reports the volume removed (E1). `VolumeBacking` has `ensure` and `claim_state`; no remove or zero exists. The claim is a kernel `O_EXCL` open of the dm node (`block/fops.c:656-659,682-683`, `block/bdev.c:563-573,608-610 @ v7.0`). ADR-0318 kept a `volume-lifecycle` reconciler with a status row as the shape for this slice.

## Decision

The volume pool port gains two operations: a read-only report of whether the volume is present (from `lvs`, never a device node; a pool that is not composed reports "unavailable", never "absent") and a reclaim: activate if inactive, open the node exclusively (a typed "held" refusal if another opener holds it; `block/fops.c:656-659,682-683`, `block/bdev.c:563-573,608-610 @ v7.0`), zero the whole device in bounded ranges with `BLKZEROOUT` (`ioctl.c:224-251`, `blk-lib.c:285-324 @ v7.0`: success means the range reads zero), release the claim, `lvremove -f`. It is idempotent and restarts from the beginning after any crash (a crash closes the fd and drops the claim, `kernel/exit.c:971 @ v7.0`); no progress is persisted. The planner requests a reclaim only when the request carried `volumes`, the declared spec has a volume, no in-scope row is `Pending`/`Running`/`Draining` (E3), and the pool reports the volume present; "done" is the pool reporting it absent. The request flag is recorded in the `DeletionRequested` revision, so it survives a restart. Without the flag, a workload whose spec declares a volume is refused (409 `volume_requires_flag`); #396 lifts that.

**No persistent marker.** The failure E2's marker guarded is a surviving writer attaching a half-erased volume. No production path launches while the head is `Deleting` (WL places nothing, the lane serialises the last launch, boot reclamation ends stray VMMs and `Pending` rows before the first tick), the claim excludes any opener for the whole zero pass, and a crash re-zeroes the whole device. A marker would be checked by `ensure`, which no path reaches in Deleting, and a data-directory wipe is already the volume feature's recorded exposure. If the user wants E2 literally, the cost is an LV tag set and cleared through lvm, an `ensure` refusal, a new persisted unavailable-cause variant (envelope and OpenAPI change) and one more model hazard.

## Alternatives considered

- **`reclaiming` LV tag with an `ensure` refusal** (E2 literally): guards an unreachable state, as above.
- **`VolumeStatus` row plus `volume-lifecycle` reconciler and start gate** (ADR-0318's kept shape): two more owners and a second copy of what `lvs` reports; the volume feature itself chose the pool report as the only truth.
- **`blkdiscard` / discard-based erase:** cannot guarantee zero read-back on every layer; rejected for the zero postcondition (K5).

## Consequences

A hung block device, an undrained claim or a persistent lvm failure stalls Deleting visibly at the erase stage; there is no cancel or force path (tracked as GH #398). Erase time is size-proportional; the contract does not depend on throughput. The simulated pool models presence, claim holder, a dirty/zero flag and removal; a Tier-3 test proves the host adapter agrees (K5, present-inactive).

Links: ADR-0311, ADR-0312, ADR-0317, ADR-0318, ADR-0385; node-local-persistent-volume feature-delta § entry contract.
