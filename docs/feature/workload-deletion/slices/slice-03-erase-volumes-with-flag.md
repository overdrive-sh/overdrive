# Slice 03 — Erase a workload's volumes with `--volumes`

**Story:** US-WD-3 | **Job:** J-OPS-008 | **Feature:** `docs/feature/workload-deletion/feature-delta.md`

## Goal
`overdrive workload delete <id> --volumes` erases and removes the volumes the deleted workload used before the workload is reported deleted, so the space returns and the data never reaches another workload. Without the flag, a workload that has a volume is refused.

## IN scope
- The `--volumes` flag (R2 = D, D14): erases only the deleted workload's own volumes, never another workload's unattached volumes; a no-op for a workload without a volume.
- The refusal: `delete <id>` without `--volumes` on a workload that has a volume is refused, the error says to pass `--volumes`, nothing changes. #396 lifts it.
- Entry contract E1-E3: Deleting ends only after the node reports the volume removed; same-id deploy refused meanwhile; exclusive claim, whole-device zero, release, then remove (no persistent `reclaiming` marker: approved deviation from E2, DD-7); present-but-inactive volume is ordinary; no erase with a `Pending` or `Running` allocation.
- The `--volumes` request recorded with the deletion revision so it survives a `serve` restart.

## OUT of scope
- The volume as an object, `volume list/delete/prune`, erasing unattached or orphaned volumes, any automatic erase (#396; R5).
- More than one volume (#364), node pinning (#366), growing (#365), snapshots.
- Services (slices 04, 05); restart and in-flight races beyond E3 (slice 06).

## Learning hypothesis
Disproves: "E1-E3 erase is safe against a launch race and a control-plane crash, and a whole-device erase of a tens-of-GiB volume fits a bounded operation." If it fails, the volume pool needs a different erase strategy (for example discard vs write-zeros) before any workload with a volume can be deleted safely.
Confirms: deletion can be offered for stateful workloads.

## Acceptance criteria
- Without `--volumes`, a workload with a volume is refused naming `--volumes`; nothing changes.
- With `--volumes`, the workload is reported deleted only after the node reports the volume removed; describe shows `erasing_volume` among what remains meanwhile.
- No other workload's volume is touched; with no volume the flag is a no-op.
- A redeploy during erase is refused naming it.
- A volume created over erased extents reads zero end to end (native metal).
- A present-but-inactive volume is erased.
- A delete accepted with `--volumes` before a `serve` restart still erases after it.
- Pool free space is restored.
- Quint specification and conformance driver for claim/erase/launch/crash; seeded sim invariant.

## Dependencies
Slice 01b; #348 delivered (`VolumeBacking`, boot probe). #396 is a later, separate feature.

## Effort and reference class
~2.5 days (smaller than first planned: no orphan reconciler, no volume discovery, the LV is derived from the workload id). DESIGN may split port/erase from the refusal. Reference class: the volume feature's launch-path `ensure` and its Quint model (`specs/quint`, `quint_node_volume.rs`).

## Dogfood moment
Native metal: deploy `herdr-box` with a real volume, write non-zero data, `delete --volumes`, create another volume over the extents, read it back; then delete a second volume-bearing workload without the flag and see the refusal.

## Pre-slice SPIKE
Yes, in DESIGN (`design.md` § contract-shaping validation): erase time and `lvm` behaviour for a 40 GiB volume, and a killed removal leaving an inactive LV, on Linux 7.0, under `spike-scratch/`.
