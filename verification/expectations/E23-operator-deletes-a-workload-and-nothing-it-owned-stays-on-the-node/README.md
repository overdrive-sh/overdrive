# E23 — an operator deletes a workload with one verb, and the VMM, allocation scope, volume, dataplane entries and VIP it owned are gone

**Surface:** E (end-to-end), O (operator CLI) and D (kernel-observable) · **KPI:** K1, K2 · **Status:** `satisfied` (narrowed: observed surfaces only; the restart claim covers the head completing after one `serve` restart with no second verb, not erase resumption, which attempt 3 alone shows; the Maglev inner maps and `retire-volume`'s purge, VIP and REVERSE_NAT state across the restart are unobserved; F-1 confirmed in attempt 3 and fixed in `aa3aab2c9`; different-fox re-check passed 2026-12-24)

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
   `SERVICE_MAP` dump (keys and `inner_map_id` only; the inner Maglev maps were not dumped, so the Maglev element is inferred from
   the key's removal) and the `REVERSE_NAT_MAP` dump carry that VIP's bytes before the delete and none after it, and `BACKEND_MAP`
   drops from three elements to one. A different Service deployed next is given the freed address (the allocator hands out the first
   free one, `crates/overdrive-dataplane/src/allocators/service_vip.rs`), so the VIP was released, not leaked.
3. **A workload with a volume is refused without `--volumes`, and erased with it (cases C, D, E).** The refusal exits non-zero
   with `workload retire-volume declares a volume; pass --volumes to delete it` (DD-9) and changes nothing. With `--volumes` the
   workload's logical volume is gone from the pool (`lvs`), and a neighbouring workload's volume is not.
4. **One `serve` restart in the middle of a delete does not strand it (case D).** The delete (`--volumes --detach`) is accepted,
   `serve` is stopped by SIGTERM immediately, and started again. With no further delete verb, `describe` reaches
   `Deleted  retire-volume was deleted at <time>` and the logical volume is gone. What the authoritative run shows is that the head
   completes after the restart with no second verb (the runner's D section only polls `describe`; the first post-restart poll already
   answers `Deleted`). It does **not** show the erase resuming across the restart: in attempt 4 the erase finished during `serve-1`'s
   shutdown drain (`serve-1.log`: `completed_during_drain=1`; `D4-lvs-serve-down.out` already shows the logical volume gone with
   serve down). Resumption of an unfinished erase is witnessed only in attempt 3 (`runs/20261224T232807.370643159Z-4007166/D4-lvs-serve-down.out`
   lists the logical volume with serve down). The purge, VIP release and `REVERSE_NAT_MAP` state of `retire-volume` (VIP `10.96.0.4`)
   across the restart are unobserved: no pre-delete control dump was taken for `.4`.
5. **Another workload is untouched (non-effect N).** Throughout, `volume-notes` (a Service with a volume, its own VIP and its own
   VMM) keeps its allocation, its `SERVICE_MAP` entry, its logical volume and size through the Job delete, the Service delete and
   the refused delete; after the serve restart it is relaunched by `serve` and is ready again with the same VIP and its volume.
6. **What the deleted workloads owned is gone from the observed surfaces (X).** After the capture's own cleanup, the pool holds
   exactly the logical volumes it held before the run, and no VMM process and no `alloc-*.scope` remains; the observed `SERVICE_MAP`,
   `REVERSE_NAT_MAP` and `BACKEND_MAP` entries and the VIP are gone or returned. **Not observed:** the per-allocation rootfs clone and
   run directories, the contents of nft rules, and the leg listeners. This is not a claim that nothing else was left on the node.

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
- A Job's `describe` attempt table has no allocation ids, so "none of the old allocations" is observed as a single attempt row with
  no `restarts:` line. The allocation id appears under Addresses (A8: `alloc-retire-job-1`); `-1` is consistent with DD-4
  (allocation indexes continue across incarnations).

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

Authoritative run: attempt 4, `evidence/runs/20261224T233620.487204338Z-4064065/` (metal run `bbbbaa3228d74251e78b6370`, `--exclusive`, `substrate=native`). The
harness manifest `evidence/verification.yaml`, `evidence/run.log` and the dirty-state receipt (`dirty-status.txt`, `dirty-diff.patch`) describe attempt 4; the same files of
attempts 1 to 3 are in `evidence/blocked-attempt-1-harness/`, `evidence/blocked-attempt-2-harness/` and `evidence/attempt-3-harness/`, each with a `NOTE.md`.
Files are append-only per command: `NAME.{cmd,start,out,exit,end}`; polls are `NAME.poll`; one line per check in `checks.tsv`.

- **Source:** commit `96f9dab1552b4a30fee1e01db16efcfbf9d28a48` (it authored E23, its runner and the example specs). The working tree was dirty: `.serena/project.yml` and
  `docs/feature/workload-deletion/deliver/.develop-progress.json` (unrelated, untouched), and `runner.sh`, which carries the corrections of attempts 2 to 4 below
  (`dirty-diff.patch`; the corrected runner is committed with this evidence). No crate source differs from the SHA. After the capture, `runner.sh` changed by one comment line only (the note above case D's SIGTERM, which wrongly said the delete had no time to finish); no executable line changed.
- **Binary:** `target/debug/overdrive`, default features, built on the box by the runner (`OVERDRIVE_BPF_NATIVE=1 cargo xtask bpf-build`, then
  `cargo build --locked --package overdrive-cli --bin overdrive`), sha256 `efedd3f93652ccbd82de52ce39dcc1bd6fde0e245402bd2e14e1e28f50c18c75` (`01-binary.out`).
- **Host:** `systemd-detect-virt` = `none`, x86_64, kernel `7.0.0-48-generic`, boot id `229cbb56-843e-4581-a4ea-0d8a61b14846` (no reboot across the attempts), Cloud Hypervisor
  v56.0.0 with sha256 `2d1a89a154df5723a20d05f30ea17f7e11cbe3655fc5934a2640c59137d531c1`, the pin `CLOUD_HYPERVISOR_SHA256_X86_64` in `infra/provision/versions.env` (`00-platform.out`).

### Attempts

| # | Run | Result |
|---|---|---|
| 1 | `runs/20261224T224518.735528419Z-3790219/` | blocked before any claim: `serve` refused to start (`guest flow forwarder operation failed`, `serve-1.log`). Cause: the `ovd_fwd` module was not loaded and had no recorded copy for the running kernel (the host had moved to 7.0.0-48). Host prerequisites then run, outside the claim: `cargo xtask metal run -- cargo xtask guest-kit-prepare` (run `0adf3d9a31b4f85fa9aa8517`) and `cargo xtask metal run --exclusive -- cargo xtask kmod-load` (run `dab3416dd80ebbf56c51b75b`). |
| 2 | `runs/20261224T225803.118763509Z-3844405/` | no workload started: Cloud Hypervisor refused every launch (`Path "/run/overdrive/vm/alloc-<id>-<n>" provided in landlock-rules does not exist`). Cause: the metal run's umask is `0027` (`00-platform.out` of attempts 3 and 4), `/run/overdrive` already existed at `0750` (`runs/...3790219/00-baseline-snapshot.out`), and serve created `/run/overdrive/vm` at `0750`, so the VMM's unprivileged uid cannot traverse to its run directory. A capture-environment defect; the runner now gives serve the appliance's environment (`umask 022`, both directories `0755`, `02b-run-dir-appliance-modes.out`) and restores the host's modes at cleanup. The delete verb worked on the Failed workloads, but every check needing a Running workload was NOT_OBSERVED: no verdict. |
| 3 | `runs/20261224T232807.370643159Z-4007166/` | every capture check OBSERVED except `N.after-serve-restart`. Cause: a capture bug (the poll read the first row of the allocation table, the earlier Terminated allocation, so the relaunched neighbour never "was Running"; `D9-neighbour-ready-after-restart.out` itself shows `alloc-volume-notes-1` Running, `Replicas 1/1`, readiness `last=pass`). Corrected in the runner. See finding F-1. |
| 4 | `runs/20261224T233620.487204338Z-4064065/` | all 30 checks in `checks.tsv` (27 capture checks and the 3 cleanup checks X.1 to X.3) OBSERVED; runner exit 0; `failed_checks=0`. |

### Observations in attempt 4 (check id, evidence file)

- **Setup.** SETUP.1: `volume-notes` Running, readiness `last=pass` (`S2-neighbour-ready.out`): alloc `alloc-volume-notes-0`, VIP `10.96.0.2`, logical volume
  `ovd-b360d226078cd1bdec4c03f2945a0930`, 1073741824 B (`S4-neighbour-identity.out`). SETUP.2: its `SERVICE_MAP` key `02 00 60 0a a0 46 06 00` (10.96.0.2, port 18080, tcp) exists before any delete
  (`S5-maps-neighbour-service-map.out`).
- **A, volume-less Job.** A.1 `retire-job` Running. A.2 (`A4-delete-job-stream.out`): `Deleting workload 'retire-job'.`, `Remaining  ending_allocations`, `Remaining  none`,
  `Deleted workload 'retire-job'.`, exit 0. A.3 (`A5-describe-job-after-delete.out`): `Deleted  retire-job was deleted at <seconds.nanos>` and nothing else. A.4: scope `alloc-retire-job-*`
  1 to 0, VMM processes 2 to 1 (`A3-snapshot-job-running.out`, `A6-snapshot-job-deleted.out`). A.5: the same spec redeployed: deploy exit 0, one attempt row, `Running`, no `restarts:` line,
  a new start marker (`c=18` before, `c=31` after; `A2-job-running.out`, `A8-job-redeployed-running.out`). A.6 (`A10-delete-unknown.out`): exit 2,
  `control plane returned HTTP 404: not_found (retire-jbo: no such workload; declared workloads: volume-notes)`. `N.after-job-delete`: neighbour unchanged. A9 (observation, no check id; `A9-delete-job-again.out`): the redeployed `retire-job` is deleted a second time, a live-allocation path:
  `Remaining  ending_allocations`, `Remaining  none`, `Deleted workload 'retire-job'.`. The redeployed incarnation's allocation is `alloc-retire-job-1` (A8, Addresses).
- **B, Service.** B.1 `service-vm-e08` Running and ready, VIP `10.96.0.3`. B.2 control: before the delete `SERVICE_MAP` (`B3-service-map-before.out`) holds `02 00 60 0a a0 46 06 00` (the neighbour) and
  `03 00 60 0a a0 46 06 00`, `03 00 60 0a a1 46 06 00` (the Service's two listeners, 18080 and 18081); `BACKEND_MAP` (`B3-backend-before.out`) holds three elements; `REVERSE_NAT_MAP` (`B3-reverse-nat-before.out`) holds two values carrying `03 00 60 0a`
  (backend `100.95.0.5`). B.3 (`B4-delete-service-stream.out`): `Remaining  ending_allocations, purging_service, releasing_addresses`, then `Remaining  purging_service, releasing_addresses`, then
  `Deleted workload 'service-vm-e08'.`. B.4 describe `Deleted`. B.5 after (`B6-service-map-after.out`, `B6-reverse-nat-after.out`): `SERVICE_MAP` holds one element, the neighbour's;
  `REVERSE_NAT_MAP` one element, the neighbour's backend `100.95.0.2` with value `02 00 60 0a a0 46 00 00`; `BACKEND_MAP` (`B6-backend-after.out`) holds one element; the bytes of 10.96.0.3 appear nowhere. The inner Maglev maps were not dumped. B.6 scope and VMM gone. `N.after-service-delete` unchanged.
  B.7 `retire-successor`, deployed next, is given VIP `10.96.0.3` (`B8-successor-ready.out`).
- **C, volume without the flag.** C.1 `retire-volume` has its own logical volume `ovd-815ba01f40df25dd5a5c8e940c10f165` (1 GiB) beside the neighbour's. C.2 (`C4-delete-without-flag.out`):
  `control plane returned HTTP 409: volume_requires_flag (workload retire-volume declares a volume; pass --volumes to delete it)`, exit 2. C.3 nothing changed
  (`C5-describe-after-refusal.out`, `C5-lvs-after-refusal.out`). `N.after-refused-delete` unchanged.
- **D, `--volumes` across one serve restart.** D.1 (`D2-delete-detach.out`): `Accepted the deletion of workload 'retire-volume' and the erasure of its volumes.`, then SIGTERM
  (`serve-1.log`: `SIGTERM received; shutting down` at 23:36:56.350Z, drain until 23:36:56.709Z, `pending_at_exit=3`), then `serve` started again (`serve-2.log`). No delete verb was run afterwards. D.2: the first
  poll after the restart (`D6-wait-deleted-after-restart.poll`, 23:36:59.334Z) already answered `Deleted  retire-volume was deleted at 1798155418.972074183` (23:36:58.972Z, after `serve-2` began).
  D.3 (`D7-lvs-after.out`): `retire-volume`'s logical volume is gone and the neighbour's remains at the same size. In attempt 4 the volume was already gone while serve was down
  (`D4-lvs-serve-down.out`): serve's drain finished the erase and the completion landed after the restart. In attempt 3 the restart came earlier: `runs/...4007166/D4-lvs-serve-down.out`
  still lists `ovd-815ba01f...` with serve down, and its `serve-2.log` shows the erase and the completion after the restart (`deleted_at` `1798154925.600`); D.1 to D.3 were OBSERVED there too.
  `N.after-serve-restart`: the neighbour is relaunched (`alloc-volume-notes-1`), Running, readiness `last=pass`, VIP `10.96.0.2`, its `SERVICE_MAP` entry present (`D9-*`, `D10-service-map-after-restart.out`).
- **E, streaming `--volumes`, no restart.** E.1 (`E1-delete-neighbour-volumes-stream.out`): `Deleting workload 'volume-notes' and erasing its volumes.`,
  `Remaining  ending_allocations, purging_service, releasing_addresses, erasing_volume`, `Remaining  purging_service, releasing_addresses, erasing_volume`, `Deleted workload 'volume-notes'.`;
  `E2-lvs-after.out`: the pool is empty; describe says `Deleted`.
- **X, cleanup.** `90-*` and `91-*`: the runner deleted what remained (`retire-successor`; the rest answered already deleted) and waited for `Deleted`; `93`: serve stopped by SIGTERM; `94`: `run-example.sh cleanup`;
  `97-cleanup-nft-overdrive-mtls`: it removed the `overdrive-mtls` nft table serve left after exiting; `98-cleanup-bpf-pins`: it removed `/sys/fs/bpf/overdrive` (both absent at the baseline);
  `98-cleanup-run-dir-mode`: `/run/overdrive` back to `750`. X.1 the pool equals the baseline (empty); X.2 no VMM process; X.3 no alloc scope.

### Findings and anomalies (recorded, not tidied)

- **F-1 (product, confirmed DD-9 violation; observed in attempt 3 only).** The first poll after the restart was `rc=1 control plane returned HTTP 404: not_found (workloads/retire-volume)`
  (`runs/...4007166/D6-wait-deleted-after-restart.poll` line 1, 23:28:45.685Z), 85 ms after the head's `deleted_at` (45.600Z); the next poll, 1.1 s later, answered the Deleted line. `alloc_status`
  (`crates/overdrive-control-plane/src/handlers.rs`) reads the head, then hydrates, then reads the workload body; a completion between the reads yields `not_found`, where DD-9 says a deleted
  workload answers 200 with its lifecycle, never 404. Fixed after the capture in `aa3aab2c9` (`alloc_status` decides from one `scan_prefix` snapshot of the head, revision and body), regression test `a_describe_overtaken_by_the_completion_of_the_delete_reads_a_consistent_lifecycle_not_unknown` (`crates/overdrive-control-plane/tests/integration/workload_deletion/delete_at_any_moment.rs`). Attempt 4 not reproducing it is not evidence of absence: its D5 snapshot moved the
  first poll out of the window. No issue was created.
- **F-2 (outside the claim; pre-existing, not caused by deletion).** A transient reverse-NAT conflict after the restart: `serve-2.log` (line 73) warns `reverse-NAT key 100.95.0.2:18080/tcp already maps to 10.96.0.2, refusing 10.96.0.3`.
  The restarted serve's in-memory guest-address pool reassigned `100.95.0.2` by launch order (`retire-successor` first) while the hydrator programmed the neighbour's previous allocation's backend from its surviving
  `service_backends` row; R-59 refused the successor's update and the hydrator retried about 1 s later (inferred from the logs; no post-restart `REVERSE_NAT_MAP` dump was taken). Readiness probes dial guest
  addresses, not the VIP, so "ready" does not show the recycled VIP was usable after the restart. No check depends on it. Tracked in #424.
- The restart's timing relative to the delete differs between attempts 3 and 4 (above); neither is a repeat of the other.
- Attempt 4's `serve` logs hold no `ERROR` line; the four WARN lines are the Aya `HASH_OF_MAPS` notice (`serve-1.log` line 2 and `serve-2.log` line 2), `skipping service-map desired projection` for the Deleting `retire-volume` after the restart (`serve-2.log` line 37), and F-2 (line 73).
- A Job's `describe` has no allocation ids and shows `Started` as a logical timestamp (`c=18,w=local`), so "fresh incarnation" is observed as one new attempt row. The Job runs `e08-server`, which never exits:
  the delete of a Job that ended on its own was not captured.
- No refutation listed above was observed in attempt 4, within the observed surfaces and subject to F-1 (seen in attempt 3) and the unobserved items stated in claims 4 and 6.

### Box final state

No `serve`, VMM, alloc scope, logical volume (`lvs overdrive` empty), nft table, netns or XDP attachment; `/sys/fs/bpf/overdrive` absent; `/run/overdrive` mode `750` and empty (attempts 2 and 3 had left an empty
`/run/overdrive/vm`; per the operator's narration it was removed by hand over ssh after attempt 4: narrated, no evidence file); `/srv/vm/overdrive-testing` as found (`kernel`, `rootfs-stage`, `rootfs.ext4`; `svm-e08` removed). Left on purpose: the loaded `ovd_fwd` module and its
recorded copy for 7.0.0-48, the guest-kit artefacts, and the box's checkout `/home/administrator/overdrive-worktrees/9a1477a3...` with its build output and this evidence directory (the finalize record cleans the checkout).
