# E23 — an operator deletes a workload with one verb and nothing it owned stays on the node

**Surface:** E (end-to-end), O (operator CLI) and D (kernel-observable) · **KPI:** K1, K2 · **Status:** `pending` (capture not yet run)

- Anchor: US-WD-1b — delete a volume-less Job and watch it go (`docs/feature/workload-deletion/feature-delta.md` § User stories; UAT "A running Job is deleted and reported deleted", "An unknown id is refused without changing anything", "Other workloads are untouched")
- Anchor: US-WD-2 — the id is reusable after a delete as a first deploy (`docs/feature/workload-deletion/feature-delta.md` § US-WD-2)
- Anchor: US-WD-3 — `--volumes` erases the volume, and a delete without it is refused for a workload that declares one (`docs/feature/workload-deletion/feature-delta.md` § US-WD-3; DD-7, DD-9 `volume_requires_flag`)
- Anchor: US-WD-4 and US-WD-5 — a deleted Service's dataplane entries go and its VIP returns to the pool (`docs/feature/workload-deletion/feature-delta.md` § US-WD-4, § US-WD-5; DD-6)
- Anchor: US-WD-6 — a `serve` restart mid-delete does not strand the delete (`docs/feature/workload-deletion/feature-delta.md` § US-WD-6; D11)
- Anchor: K1 and K2 (`docs/feature/workload-deletion/feature-delta.md` § Outcome KPIs), and Definition of Done item 3 with user ruling 2 of 2026-12-07: the real-kernel evidence for the dataplane purge is this finalize capture, not a Tier-3 `bpftool` test

This is a point-in-time feature-verification record (`.claude/rules/verification.md`), not a test. It does **not** duplicate the
recurring tests that prove each part in process or in a guest: the Tier-1 `workload_deletion` suite
(`crates/overdrive-control-plane/tests/integration/workload_deletion/`), the seeded crash-at-each-stage invariants, the Quint
conformance driver (`crates/overdrive-control-plane/src/quint_workload_deletion.rs`), and the native-metal erase test (K5, zeroed
extents on reuse). It records, once, what an operator sees and what the kernel holds when the built `overdrive` binary deletes
real workloads on a real node.

## The claim

An operator runs the built default-feature `overdrive` binary (`serve`, `deploy`, `workload delete`, `workload describe`) on a
native-metal node with a volume pool, against checked-in example specs (`examples/workload-deletion/`, plus the existing
`examples/service-kind-vm-workloads/service.toml` and `examples/node-local-volume/volume-service.toml`), and observes:

1. **A volume-less Job is deleted by the verb alone (case A).** `overdrive workload delete retire-job` streams
   `Deleting workload 'retire-job'.` and ends with `Deleted workload 'retire-job'.`; `describe` then answers the single line
   `Deleted  retire-job was deleted at <time>`; its allocation scope and VMM process are gone. Deploying the same spec afterwards
   is a first deploy: one running attempt, no `restarts:` line, none of the old attempt rows. Deleting a never-declared id
   exits non-zero, names the id and lists the declared workloads.
2. **A deleted Service leaves no dataplane entry and returns its VIP (case B).** For a Service with a platform-issued VIP, the
   `SERVICE_MAP` dump (which holds the Maglev inner tables) and the `REVERSE_NAT_MAP` dump carry that VIP's bytes before the
   delete and none after it. A different Service deployed next is given the freed address (the allocator hands out the first
   free one, `crates/overdrive-dataplane/src/allocators/service_vip.rs`), so the VIP was released, not leaked.
3. **A workload with a volume is refused without `--volumes`, and erased with it (cases C, D, E).** The refusal exits non-zero
   with `workload retire-volume declares a volume; pass --volumes to delete it` (DD-9) and changes nothing. With `--volumes` the
   workload's logical volume is gone from the pool (`lvs`), and a neighbouring workload's volume is not.
4. **One `serve` restart in the middle of a delete does not strand it (case D).** The delete (`--volumes --detach`) is accepted,
   `serve` is stopped by SIGTERM immediately, and started again. With no further delete verb, `describe` reaches
   `Deleted  retire-volume was deleted at <time>` and the logical volume is gone. The first post-restart answer is recorded
   whatever it is.
5. **Another workload is untouched (non-effect N).** Throughout, `volume-notes` (a Service with a volume, its own VIP and its own
   VMM) keeps its allocation, its `SERVICE_MAP` entry, its logical volume and size through the Job delete, the Service delete and
   the refused delete; after the serve restart it is relaunched by `serve` and is ready again with the same VIP and its volume.
6. **The node is left clean (X).** After the capture's own cleanup, the pool holds exactly the logical volumes it held before
   the run, and no VMM process and no `alloc-*.scope` remains.

## Substrate

`native-metal` (see `execution-substrate`): a KVM-capable x86_64 node provisioned with the volume pool (the partition labelled
`overdrive-volumes`, the physical volume and the `overdrive` volume group) and a built default-feature `overdrive` binary. The
capture runs `serve` as the node's own, so it needs the host to itself: `cargo xtask metal run --exclusive --`. Lima, a virtualized
host and a nested guest are not substitutes: the claim is about kernel maps, logical volumes and VMM processes of a real node.

## Cases and the checks the runner records

Every check is one line of `checks.tsv` (`OBSERVED` or `NOT_OBSERVED`, with a detail). A `NOT_OBSERVED` is a finding, never tidied.

| Case | Checks | What is observed |
|---|---|---|
| Setup | SETUP.1, SETUP.2 | the neighbour `volume-notes` is Running and ready; its VIP has a `SERVICE_MAP` entry (the control that makes the later "absent" checks meaningful) |
| A: volume-less Job | A.1–A.6 | Running before; the delete stream text and exit 0; describe's single `Deleted` line; scope and VMM gone; redeploy is a first deploy; unknown id refused |
| B: Service | B.1–B.7 | VIP in `SERVICE_MAP` before (control); stream ends `Deleted`; describe `Deleted`; VIP absent from `SERVICE_MAP` and `REVERSE_NAT_MAP` after; scope and VMM gone; a different Service takes the freed VIP |
| C: volume without the flag | C.0–C.3 | the volume workload has its own logical volume; the refusal text and non-zero exit; nothing changed |
| D: `--volumes` across a serve restart | D.1–D.3 | accepted then SIGTERM; after the restart and with no delete verb run, describe reaches `Deleted`; the logical volume is gone and the neighbour's remains |
| E: `--volumes`, streaming, no restart | E.1 | the running neighbour is deleted with `--volumes`: stream ends `Deleted`, its volume is gone |
| N: the neighbour | N.* | after A, B and C the neighbour is the same allocation, Running, with the same `SERVICE_MAP` entry and the same volume row; after D it is ready again with the same VIP |
| X: cleanup | X.1–X.3 | the pool, VMM processes and alloc scopes are back to the pre-run state |

## Edge cases the capture includes

- The Job is stopped by nothing before the delete: it is Running when the delete is accepted (the live-allocation path).
- The same id (`retire-job`) is deleted twice in one run, with a redeploy between: the second delete is of a second incarnation.
- A Service with two listeners (18080 and 18081): the dataplane check looks for the VIP's bytes anywhere in the dumps, so both
  ports' entries are covered, not one.
- A workload with a volume is deleted by two different routes (detached across a restart; streamed with no restart).
- The unknown id is a near-miss of a declared one (`retire-jbo` for `retire-job`).

## Non-effects (what must not happen)

- The delete does not stop, restart or re-address any other workload: the neighbour's allocation id is unchanged across the Job
  delete, the Service delete and the refusal (N checks).
- The refusal without `--volumes` changes nothing: no Deleting line, same allocation, same volume row.
- No logical volume other than the deleted workload's own disappears: the neighbour's volume row (name and size) is read before
  and after every delete that does not target it.
- A delete does not need a second invocation: after the serve restart the capture only reads (`D6-wait-deleted-after-restart.poll`
  lists every poll; the command log shows no `delete` between the restart and the `Deleted` answer).

## What would refute it

Any one of these observed in the captured output refutes the claim:

- the delete stream ends without `Deleted workload '<id>'.`, or describe afterwards shows anything but the one `Deleted` line;
- the Job's scope or VMM process outlives its `Deleted` answer;
- the deleted Service's VIP bytes appear in `SERVICE_MAP` or `REVERSE_NAT_MAP` after its `Deleted` answer, or the next Service is
  given a different address than the freed one while the first-free allocator rule predicts the freed one;
- a delete of a workload with a volume is accepted without `--volumes`, or its refusal text omits `--volumes`, or the refused
  delete changes the workload or the pool;
- after the serve restart the delete stays Deleting, or needs the verb run again, or the volume is still in the pool;
- the neighbour's allocation, `SERVICE_MAP` entry or logical volume changes during a delete that does not target it;
- a logical volume, VMM process or alloc scope of the run is left on the node after the capture's cleanup.

## Known gap and what is not claimed

- **X-1 / [#423](https://github.com/overdrive-sh/overdrive/issues/423) is a known gap, not claimed.** A deleted Service's *public
  Route* can reach another workload through a recycled VIP (the gateway keeps its frozen frontend). This capture deploys no
  Route and makes no claim about public ingress after a delete.
- Not observable from the operator surface or the kernel, so not claimed here (their evidence is the Tier-1 per-port assertions):
  release of the mesh frontend address `F`, eviction of listener facts, removal of the healthy `service_backends` row, and the
  mesh name answering NXDOMAIN (no DNS lookup is made). The VIP release is observed indirectly, through the next Service's
  address (B.7).
- The restart in case D is a clean stop (SIGTERM) and start of `serve`, not a crash. Crash at each stage is the seeded
  invariant's claim (`crash_at_each_stage_resumes`).
- The zeroed-extents property of the erase (K5) is the native-metal erase test's claim; this capture checks only that the
  logical volume is gone.
- No timing, throughput or erase-duration claim is made.
- The Job's allocation id is not shown by `describe` (a Job prints an attempt table), so "none of the old allocations" is
  observed as a single attempt row with no `restarts:` line.

## Capture steps

The runner (`runner.sh`) does, in order, through the built binary only (the numbers match the evidence file prefixes):

1. `00`: substrate probes, a baseline of VMM processes, alloc scopes, logical volumes, nft tables, netns, bpf pins and XDP links.
2. `01`–`02`: `cargo xtask bpf-build`, the default-feature `cargo build --locked -p overdrive-cli --bin overdrive`, binary sha256,
   `examples/node-local-volume/run-example.sh prepare`; then `serve` (the example's own command line).
3. `S`: deploy `volume-notes`; wait for readiness; record its allocation, VIP, logical volume and `SERVICE_MAP` entry.
4. `A`: deploy `retire-job`; delete it (streaming); describe; snapshot; redeploy; delete again; delete `retire-jbo`.
5. `B`: deploy `service-vm-e08`; dump the maps; delete it (streaming); dump the maps; deploy `retire-successor`; read its VIP.
6. `C`: deploy `retire-volume`; delete without `--volumes`; describe and `lvs`.
7. `D`: `delete --volumes --detach retire-volume`; SIGTERM `serve` at once; start `serve` again; poll `describe` (read only) until
   `Deleted`; `lvs`; wait for the neighbour to be ready again.
8. `E`: `delete --volumes volume-notes` (streaming); `lvs`; describe.
9. Cleanup (`9x`): delete anything left (`--volumes --detach`), stop `serve`, `run-example.sh cleanup`, remove only host state
   the run created, then the `X` checks.

Files are append-only per command: `NAME.{cmd,start,out,exit,end}`; polls are `NAME.poll`. Each run has its own directory under
`evidence/runs/<run-id>/`; the harness writes `evidence/verification.yaml`, `run.log` and the dirty-state receipt.

Invocation (the runner is outside the ordinary `metal run` grammar; the local environment does not reach the box, so the one
input is an `env` word):

```bash
cargo xtask metal run --exclusive -- env OVERDRIVE_E23_CONFIRM=1 verification/harness/run-expectation.sh E23
```

## Evidence

Not captured yet.
