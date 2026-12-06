# Feature-Delta — workload-deletion (DISCUSS)

> Status: DISCUSS authored 2026-12-06 by Luna (nw-product-owner), revised the same day to the user's rulings R1-R5 (all decided, below). Lean density, Tier-1 `[REF]` sections. Slice briefs under `slices/`. DISCUSS owns WHAT; mechanism (reconciler shape, revision/incarnation encoding, erase strategy) stays open for DESIGN. No GitHub issue was created and no deferral is recorded without an existing issue number.

## Reading checklist

- ✓ `.context/workload-deletion/issue-211.md` (body and all four comments; the comments supersede the body), `issue-348.md`, `issue-320.md`, `issue-337.md`, `issue-380.md`, `issue-355.md`, `issue-366.md`, `issue-364.md`, `issue-388.md`
- ✓ `docs/feature/node-local-persistent-volume/feature-delta.md` (§ Entry contract for the workload-deletion slice, § Scope limitations; the rest by grep)
- ✓ `docs/product/jobs.yaml` (J-OPS-003, J-OPS-004 and J-OPS-005 to J-OPS-007 read in full; changelog), `docs/product/personas/ana-platform-engineer.yaml`, `devon-platform-engineer.yaml`, `docs/product/journeys/tunnel-into-a-vm-service.yaml`
- ✓ `docs/feature/operator-tcp-tunnel/feature-delta.md` (DISCUSS format reference)
- ✓ `CLAUDE.md`, `.claude/rules/{reconcilers,rust,design,development,testing,verification}.md` as loaded context
- ✓ Code, read through three delegated read-only sweeps (file:line below are from those sweeps; `grep` confirmed `DeregisterLocalBackend`, `LOCAL_BACKEND_MAP` and `retire_allocations_below` have no hit under `crates/`): operator CLI and control-plane routes; reconcilers, allocators and in-memory holds; observation store, volumes and host artifacts
- ⊘ ADRs 0311, 0317, 0318 (read through the volume feature-delta, not opened); `docs/product/vision.md`; live `gh issue view` (no shell in this run; the issue files in `.context/` are the source)
- ⊘ DIVERGE and DISCOVER artifacts for this feature: none exist. Recorded as a risk: there is no validated job; J-OPS-008 is minted from the issue thread and the code, not customer research.

## Source corrections (the issue text is behind the code)

| Statement in #211 or its siblings | Code today |
|---|---|
| Submit route is `POST /v1/jobs`, key `jobs/<id>` | `POST /v1/workloads`, key `workloads/<id>` (`handlers.rs:303`; `aggregate/mod.rs:1720`) |
| `job stop` evicts the workload's listener facts | It does not. Listener facts survive a stop on purpose so the hydrator can purge the backend (ADR-0062 R-76; `handlers.rs:~928-935`) |
| `DeregisterLocalBackend`, `LOCAL_BACKEND_MAP`, `REVERSE_LOCAL_MAP` have no producer | Removed with the local-backend path (ADR-0322, #351); no hit under `crates/` |
| `handlers.rs:678` / `workload_lifecycle.rs:397` / `:247` / `:1531` | Now `handlers.rs:897` (`stop_workload`); reconciler lives in `crates/overdrive-reconcilers/src/workload_lifecycle.rs` (GC branch `~:797-830`, release gate `:1316-1323`, View stamp `:275`, field `:2171`) |
| #337 and #320 cite "ADR-0220" as terminal-allocation retirement | `adr-0220-embed-single-node-public-ingress-in-overdrive-serve.md` is a different decision; no retirement ADR exists in `docs/product/architecture/`, and `retire_allocations_below` appears nowhere in the repo. Terminal-row retirement is not implemented and not designed in this tree. DESIGN verifies before relying on it |

## `[REF]` Persona

**Ana Moreno** (`docs/product/personas/ana-platform-engineer.yaml`), Overdrive platform engineer, now through a fifth lens: **operator retiring a workload**. She has a retired Service, and a dev box `herdr-box` whose 40 GiB node-local volume holds her repositories and `target/` directory. `job stop` ends the instance and keeps everything. Her only cleanup today is deleting the data directory, which destroys every other workload and leaves the volumes behind. She erases the volume deliberately, with `--volumes`, like `docker compose down -v`. Persona file extended with the entry point, trigger and success signal.

## `[REF]` JTBD one-liner

New job **J-OPS-008** (minted, added to `docs/product/jobs.yaml`): *When I am finished with a workload I deployed and the only verbs are `job stop` and `workload restart`, I want one verb that withdraws the declaration and drives the node to release everything the workload owned (its volumes when I ask for them), shows that it is in progress and when it is finished, refuses a redeploy of the id onto half-removed state, and survives a `serve` restart at any point, so I can reclaim space and addresses without wiping the data directory, a deleted workload's data never reaches another workload, and a later deploy of the same id behaves as a first deploy.*

Why minted: the progress (retire a workload completely, reuse the id) and the failure modes (a half-deleted workload, residue on the node, a redeploy onto old data) differ from J-OPS-003, which names deletion (#211) as the verb it does not serve. `relates_to` J-OPS-003, J-OPS-004. Forces: **Push** no deletion path, stop keeps everything, data-dir wipe is the only cleanup. **Pull** one verb, a visible Deleting state, the id and space back. **Anxiety** deleting the wrong workload; a delete that stalls with the volume erased but the name still held, or the reverse; a redeploy that attaches old data. **Habit** `job stop` and `workload restart` stay non-destructive.

## `[REF]` Locked decisions

| ID | Decision | Source |
|---|---|---|
| D1 | Persona is Ana Moreno (extended); job is J-OPS-008 (minted). Feature type cross-cutting. | Config + this wave |
| D2 | **Full deletion**: the verb withdraws the workload's declaration and the node converges to hold nothing the workload owned (inventory below). The workload's volumes are erased only when the operator passes `--volumes` (R2). | User ruling |
| D3 | The frontend `F` and the service VIP are released on delete and **never on stop or restart**. `job stop` stays transient and keeps the declaration. | #211 comment 1; ADR-0049 amendment, ADR-0072 |
| D4 | VIP and `F` release is **decided from allocator state and retried until the allocator reports the address free**. No View field says "already released"; `released_for_deletion` is deleted. Pacing inputs (attempts, last failure time) may live in the View. | #211 comment 3; `reconcilers.md` § "A View decides when to act" |
| D5 | The local-backend teardown items (`DeregisterLocalBackend`, `LOCAL_BACKEND_MAP`, `REVERSE_LOCAL_MAP`) are **out**; that path was removed (ADR-0322). Teardown covers `DataplaneUpdateService(vip, [])` with `SERVICE_MAP`/Maglev/`REVERSE_NAT_MAP` cleanup, VIP release, `F` release, and ending allocations. | #211 comment 4 |
| D6 | Volume erase (only under `--volumes`) obeys the entry contract: **E1** complete the delete (leave Deleting) only after the node reports the volume removed, and refuse a same-id redeploy meanwhile; **E2** take the exclusive claim, mark `reclaiming` before erasing, zero the whole device, then remove it, and treat a present-but-inactive volume as ordinary; **E3** plan erase only when the workload has no `Pending` or `Running` allocation. | #211 comment 5; volume feature-delta § Entry contract |
| D7 | **Deleting is an observable state.** From acceptance until completion the workload is reported as Deleting; it is never reported as gone while an allocation, a volume being erased or an address it owns is still held. After completion describe reports it as Deleted, not 404. | Requirement from E1 and the Ana arc; R4 |
| D8 | **A same-id deploy is refused while the id is Deleting**, naming the state (and, when it applies, the volume still reclaiming). After completion the id deploys as a first deploy. | E1; R4 |
| D9 | **Idempotent and total over states**: delete accepts a Running, stopped, Pending or crash-looping workload; a repeat delete during Deleting is accepted and reports the same in-progress state; a repeat after completion reports Deleted and exits zero; a never-declared id is refused with a named error and changes nothing. | UX depth (Comprehensive) |
| D10 | **Delete appends a deletion revision; it does not erase the spec history.** Live per-workload keys other than revisions (`workloads/<id>/stop`, `/kind`, and any other sibling) are removed, decided structurally by the key type, never from a hand-listed set. Revision rows (`workloads/<id>/revisions/<hash>`) and the `current` pointer persist under a fixed retention bound; the operator-tunable knob is #180's. | R4; `rust.md` § "A key prefix and its record classifier are ONE SSOT" |
| D14 | **A volume is erased only on request.** `workload delete <id> --volumes` erases the volumes the deleted workload used (like `docker compose down -v`), never another workload's unattached volumes; a host-wide sweep is `volume prune` in #396. Without `--volumes`, a workload that has a volume is refused (error names `--volumes`); #396 lifts the refusal. A workload with no volume: `--volumes` is a no-op. Nothing erases a volume automatically. | R2 = D; #396 |
| D15 | **Incarnation.** Every create mints a system incarnation id that scopes the workload's observation rows and reconciler Views; a same-id redeploy never reads an earlier incarnation's. Delete never deletes observation rows (space reclaim stays with #320). | R4 |
| D16 | **Deletion audit.** A bounded deletion record, separate from state rows, designed together with #265; actor `unattributed` until #81. | R4 |
| D11 | **Convergent and restart-safe**: a `serve` restart at any point of a delete finishes it without operator action (observe, diff, converge; `reconcilers.md` Bar 1 at minimum). | `reconcilers.md`; appliance OS has no operator shell |
| D12 | **Driven only through production entry points**: real `overdrive serve`, real `overdrive deploy`, the new delete verb. No test-installed rule, map entry, listener, row or address. A `Sim*` adapter at a port boundary is allowed. | CLAUDE.md § vertical slices |
| D13 | Deleting one workload touches nothing owned by another workload. | Requirement |

## `[REF]` Premise grounding (every state produced by `serve` + `deploy`)

| State the feature must handle | Production producer |
|---|---|
| Running, stopped, Pending and crash-looping workloads | `POST /v1/workloads` (`handlers.rs:303`), `stop_workload` (`:897`), `WorkloadLifecycle` convergence |
| A Service with VIP, `F`, listener facts, `service_backends` rows, SERVICE_MAP entries | submit step 4a `frontend_addr_allocator.assign` (`handlers.rs:448`), step 4b `allocator.allocate(digest)`, `listener_facts.upsert` (`handlers.rs:~555`); `ServiceLifecycle` writes the row, `ServiceMapHydrator` programs the map |
| A volume | `[vm.volume]` in a deployed VM workload; `VmDriver::attach_volume` → `VolumeBacking::ensure` (`vm_driver.rs:1397-1445`) when `compose_volume_backing` finds the pool (`lib.rs:3646`) |
| A workload whose intent is withdrawn while allocations or rows remain | **Not produced today.** Nothing deletes a `workloads/*` key except `workload restart` clearing `/stop` (`handlers.rs:1019-1025`). This is the gap the feature closes; the GC branch (`workload_lifecycle.rs:~797-830`) is currently unreachable in production. |
| An LV with no declared workload | Produced by a data-directory wipe (volume feature-delta § Exposures, ADR-0313). Not this feature's input: nothing erases it automatically (R5); the volume object and `volume prune` are #396. |

## `[REF]` Inventory: what a delete must account for

Verdict: **removes** (the delete must), **already** (the existing alloc-stop path does it once allocations end), **leaves** (and why), **open** (DESIGN question or user decision). Citations from the code sweeps; `~` marks approximate lines.

| Artifact | Created / read at | Today on intent withdrawal | Verdict |
|---|---|---|---|
| `workloads/<id>` body, `current` pointer, `revisions/<hash>` rows | `submit_workload` `put_if_absent` (`handlers.rs:~540`); revision rows and pointer are #397 (split from #180 items 1–3), built here | body never deleted | **changes** (S01): delete appends a deletion revision and points `current` at it; history kept under a fixed retention bound (D10) |
| `workloads/<id>/stop` | `stop_workload` (`aggregate/mod.rs:1770`) | cleared only by `restart` (`handlers.rs:1024`); a stale one would pre-stop a fresh deploy | **removes** (S01, S02) |
| `workloads/<id>/kind` | submit (`handlers.rs:508`; key `:1811`) | never deleted; an absent kind defaults to Service (`workload_lifecycle.rs:~573`) | **removes** (S01) |
| `workloads/<id>/generation` (restart) | `restart` `IncrementU64` (`:1789`) | never deleted; monotone by design | **open** OQ5: DESIGN reconciles with the new spec generation |
| any other non-revision key under the prefix | `IntentKey::workload_prefix` / `is_canonical_workload_record` (`:1740/1757`) | invisible to scans by design | **removes** structurally (D10) |
| Deletion audit record | new (D16) | none | **adds** (S01), bounded, with #265; actor `unattributed` |
| Running allocations, VMM, cgroup scope, run dir, rootfs clone, guest lease, CID, probe tasks, listener board | `StopAllocation` path (`action_shim/mod.rs:3191-3345`, `vm_driver.rs:1786`, `guest_network.rs:1107`) | GC branch stops **Running** rows only | **already** for Running; **Pending/Draining skipped** → S06 |
| mTLS legs per allocation | `MtlsInterceptWorker::stop_alloc` (`mtls_intercept_worker.rs:2775`) | on alloc stop | **already** |
| SVID held in `IdentityMgr` | `DropSvid` when `¬running ∧ held` (`svid_lifecycle.rs:544-550`) | removed after the allocation ends | **already** |
| `issued_certificates` audit rows | append-only observation rows | no delete path | **leaves**: an audit trail, a property of the mechanism, not a limitation |
| Service VIP (allocator entry `alloc/v\x01<digest>`) | `persistent_service_vip.rs:58`, release `:291` | `service_vip_release_emission` (`workload_lifecycle.rs:1316`) needs `service_spec_digest`, which `read_job` zeroes with the intent (`:505`, `:1323`) → never fires; act-once View marker (`:275`, `:2171`) | **removes** (S05); the digest is read from the last live revision, which the deletion revision keeps |
| Frontend `F` (in-memory, keyed by `MeshServiceName`) | `assign` (`handlers.rs:448`); rebuilt at boot from intent scan; `release` (`frontend_addr_allocator.rs:233`) | no production caller | **removes** (S05); cluster-consistency is #388 |
| Listener facts (in-memory) | `upsert` at submit; `remove_workload` (`listener_facts.rs:196`) | no production caller; evicting before the purge lands strands the slot (`project_service_desired` returns `Err`) | **removes**, after the purge (S04); **open** OQ1 |
| `service_backends` row | written by `ServiceLifecycle` | no delete in the `ObservationStore` trait; with the intent gone `ServiceLifecycle` hydrates empty and writes nothing (`service_lifecycle.rs:~1003, ~1113`), so the stale healthy row stands | **removes or inerts** (S04); **open** OQ1 (the row is incarnation-scoped, D15; the dataplane purge must still complete) |
| SERVICE_MAP / Maglev / REVERSE_NAT entries | `ServiceMapHydrator` (`service_map_hydrator.rs`) | purge on stop works because facts and row exist; after withdrawal the stale row reads as "already programmed" | **removes** (S04) |
| NameIndex / `ServiceBackendsResolve` / `BackendIndex` (DNS name `<id>.svc.overdrive.local`) | folded from `service_backends` rows and the allocator snapshot | stays stale until the row changes | **removes** as a consequence (S04) |
| Public L7 Route naming the workload | `public-ingress/route-set` singleton, `Route.service_listener.service: WorkloadId` (`public_ingress.rs:373-380`, `route_set.rs`) | untouched; gateway answers `ServiceAbsent` (`gateway/frontend.rs:40-68`) | **leaves** (R3): left declared, named in the delete output (S04) |
| Raw-TCP public exposure | the `listeners` list inside the Service intent; no separate store | vanishes with the intent and the listener facts | **removes** as a consequence (S04); withdrawing one exposure alone is #380 |
| Node-local volume (LV `ovd-<first 32 hex of sha256(WorkloadId)>` in VG `overdrive`) | `VolumeBacking::ensure` / `claim_state` only (`volume_backing.rs:92,119`; host impl `:152,234,295,322`) | no remove, list, zero or `reclaiming` marker exists; no volume status row | **removes only under `--volumes`** (S03, D14); without the flag the delete is refused; **open** OQ7 |
| `alloc_status`, `probe_result`, lifecycle-occurrence rows of the workload | no delete or retire method on `ObservationStore` (`observation_store.rs:1508`) | persist | **leaves** (D15): scoped by incarnation so the next incarnation never reads them; space reclaim is #320's |
| Reconciler Views keyed by the workload | `WorkloadLifecycleView` (`restart_counts`, `last_failure_seen_at`, `issued_generation`, `released_for_deletion`, reclaim maps; `:2128-2190`), `ServiceLifecycleView`, hydrator `retries` | `ViewStore::delete` (`view_store/mod.rs:219`) has no production caller; the runtime never prunes a vanished target | **inert by incarnation scoping** (S02, D15); **open** OQ4 (target membership) |
| `node_health`, `workflow/all`, `node/<id>` targets, gateway SVID | per node or global | not workload-scoped | **leaves** (nothing to do) |

## `[REF]` Scope assessment: PASS with a flag

6 stories, 5 bounded contexts touched (operator CLI/HTTP, intent store and workload lifecycle, service dataplane and allocators, volume backing, observation store), effort roughly 11 to 13 days across six slices. Oversized signals met: 1 (more than 3 contexts), because the work is cross-cutting by construction; the story count and the walking-skeleton integration points (CLI, route, intent store, reconciler) are under the thresholds. The volume object was already split out into its own feature (#396, R2); splitting the rest by outcome would break D2 (full deletion), so it stays one feature cut into six production-drivable slices. Slice 01 grew (revision history substrate, #397 (split from #180 items 1–3), is its carrier) to about 3 days, the top of the bound; slice 03 (volume erase) carries a Quint obligation. DESIGN may split either, which this wave would accept.

## `[REF]` Decisions (user rulings, 2026-12-06: all decided)

- **R1, verb.** `overdrive workload delete <id>`, route `DELETE /v1/workloads/:id`. Waits and streams progress by default; `--detach` returns once the delete is accepted.
- **R2 = D, volumes** (evidence: `docs/research/orchestration/workload-deletion-volume-lifecycle-comprehensive-research.md`). A volume becomes a first-class object in a separate feature, **#396**. Here: `workload delete <id> --volumes` erases the volumes the deleted workload used (claim, mark `reclaiming`, zero, remove; #211 E2/E3), like `docker compose down -v`, and never touches another workload's unattached volumes (a host-wide sweep is `volume prune` in #396). `workload delete <id>` without `--volumes` on a workload that has a volume is refused, the error says to pass `--volumes`, because otherwise the volume would be left detached and invisible; #396 lifts the refusal. A workload without a volume: `--volumes` is a no-op. The old `--yes` acknowledgement and the automatic orphan-volume reconciler are dropped.
- **R3, Routes.** Left untouched and named in the delete output.
- **R4, state history** (evidence: `docs/research/architecture/state-history-deletion-audit-comprehensive-research.md`).
  - **Intent:** delete appends a deletion revision. The workload is `Deleting` and holds its id (a same-id redeploy is refused) until teardown completes; spec history is kept under a fixed retention bound, the tunable knob is #180's.
  - **#180 subset built here:** items 1-3 (revision rows `workloads/<id>/revisions/<hash>`, a `current` pointer, a spec `generation`). DESIGN reconciles that generation with the restart `/generation` key.
  - **Incarnation:** a system-minted incarnation id per create scopes observation rows and reconciler Views. Delete never deletes observation rows; reclaiming their space stays with #320.
  - **Audit:** a bounded deletion record separate from state rows, designed with #265; actor `unattributed` until #81.
  - **After the delete:** `describe` reports the workload as deleted rather than 404 (minimal; the deletion revision makes it possible).
- **R5, orphan volumes.** Resolved by R2: nothing erases a volume automatically.

## `[REF]` User stories

All trace to **J-OPS-008**. Persona Ana Moreno. Working verb `overdrive workload delete <id>` (R1). No story is `@infrastructure`: every slice carries a value story.

### US-WD-1: Delete a volume-less Job and watch it go

**Job:** J-OPS-008

**Elevator Pitch:**
- **Before:** Ana's finished Job `nightly-report` can only be stopped; its declaration stays and `overdrive job list` shows it forever.
- **After:** Ana runs `overdrive workload delete nightly-report` and `overdrive workload describe nightly-report`; the verb streams progress until done, and describe then says `nightly-report was deleted`; `overdrive job list` no longer shows it.
- **Decision enabled:** Ana decides the workload is really gone and reclaims the id, without wiping the data directory.

**Problem:** Ana Moreno deployed `nightly-report` (a VM Job) and `web` (a Service). She is done with `nightly-report`. Stop keeps the declaration; the only cleanup is deleting the data directory, which would also destroy `web`.

**Who:** Operator on a single-node dev host; irreversible actions make her careful.

**Solution (behavior):** `overdrive workload delete <id>` (waits and streams by default, `--detach` returns once accepted) appends a deletion revision, drives allocations to an end, keeps the workload Deleting until done, then reports it Deleted (D7, D9, D10, D16). This story's inputs are volume-less workloads; the volume refusal and `--volumes` arrive in US-WD-3, before the feature ships.

**Domain examples:**
1. Running Job: `nightly-report` is Running; Ana deletes it; describe shows Deleting then deleted; `web` keeps serving.
2. Stopped workload: `nightly-report` was stopped last week; delete succeeds, removes the stop marker and the other live keys, and appends the deletion revision with its audit record (actor `unattributed`).
3. Unknown id and repeat: `nightly-reprot` (typo) is refused naming the id and listing declared workloads; a second delete of `nightly-report` while Deleting reports the same in-progress state and starts no second teardown.

**UAT scenarios:**
```gherkin
Scenario: A running Job is deleted and reported deleted
  Given Ana deployed "nightly-report" and it is Running
  When Ana deletes "nightly-report"
  Then describe shows "nightly-report" as Deleting while its allocation ends
  And once the allocation has ended describe reports "nightly-report" was deleted
  And "overdrive job list" no longer lists it

Scenario: A stopped workload can be deleted
  Given "nightly-report" was stopped with "overdrive job stop"
  When Ana deletes "nightly-report"
  Then describe reports it deleted and no live key other than revision history remains

Scenario: An unknown id is refused without changing anything
  Given no workload named "nightly-reprot" was ever declared
  When Ana deletes "nightly-reprot"
  Then stderr names the unknown id and lists the declared workloads
  And the exit status is non-zero and no workload changed

Scenario: A repeated delete is accepted and starts no second teardown
  Given "nightly-report" is Deleting
  When Ana deletes "nightly-report" again
  Then the verb reports it is already Deleting and exits zero

Scenario: Other workloads are untouched
  Given "web" is Running and serving
  When Ana deletes "nightly-report"
  Then "web" stays Running and keeps its VIP, mesh name and volume
```

**Acceptance criteria:**
- [ ] `delete` on a Running, stopped or crash-looping workload ends with describe reporting it deleted, and no allocation, VMM or run directory left.
- [ ] Between acceptance and completion describe reports Deleting; it never reports it deleted while an allocation is still ending (D7). `--detach` returns once accepted; the default waits and streams.
- [ ] The delete appends a deletion revision and repoints `current`; non-revision live keys are gone, decided from the prefix (D10); spec history persists under the fixed bound.
- [ ] A bounded deletion audit record exists, separate from state rows, with actor `unattributed` (D16).
- [ ] Never-declared id: non-zero exit, named error, nothing changed. Repeat during Deleting: exit zero, same state (D9).
- [ ] Another workload's allocations, VIP, mesh name and volume are unchanged (D13).
- [ ] Driven through real `serve` + `deploy` + the verb, no test-installed state (D12).

**Technical notes:** builds #397 (split from #180 items 1–3) (revision rows, `current` pointer, spec `generation`); the GC branch today stops Running rows only. After the history retention bound a deleted id may read as unknown. **Dependencies:** none unmet. **KPIs:** K1, K4.

### US-WD-2: Reuse the id after a delete as a first deploy

**Job:** J-OPS-008

**Elevator Pitch:**
- **Before:** Even after a delete, Ana would not trust redeploying `nightly-report`: it might inherit the old restart budget, crash history, a sticky stop marker or old allocations.
- **After:** Ana runs `overdrive deploy nightly-report.toml` after the delete completes and `overdrive workload describe nightly-report`; she sees one fresh allocation Running, restart count 0 and none of the old allocations. During Deleting the same deploy is refused with `nightly-report is Deleting`.
- **Decision enabled:** Ana decides the name is hers to reuse and that a deploy is safe to run immediately after a delete.

**Problem:** Ana's `nightly-report` had exhausted its restart budget (5 restarts, `RESTART_BACKOFF_CEILING`) before she deleted it. A redeploy that inherits that budget would fail on its first crash; one issued during Deleting could attach half-removed state.

**Solution (behavior):** a system-minted incarnation id per create scopes observation rows and reconciler Views, so a same-id deploy starts clean without deleting any row (D15); a deploy on a Deleting id is refused (D8).

**Domain examples:**
1. Clean reuse: after completion Ana deploys a new `nightly-report.toml`; describe shows one allocation, restart count 0.
2. Refused during Deleting: Ana runs `deploy` twelve seconds into the delete; it is refused naming Deleting and writes nothing.
3. Same bytes, not "unchanged": she redeploys the identical spec after completion; the result is a fresh deploy, not the "unchanged" answer a live identical spec gets, and the workload is not pre-stopped.

**UAT scenarios:**
```gherkin
Scenario: A redeploy after completion starts with a fresh restart budget
  Given "nightly-report" had exhausted its restart budget and was deleted
  When Ana deploys "nightly-report" again after the delete completed
  Then describe shows one new allocation and restart count 0
  And none of the old allocations are listed

Scenario: A redeploy during Deleting is refused
  Given "nightly-report" is Deleting
  When Ana deploys "nightly-report"
  Then the deploy is refused naming the Deleting state
  And nothing is written for the id

Scenario: An identical spec is a fresh deploy after completion
  Given "nightly-report" was stopped and then deleted, and its deletion completed
  When Ana deploys the same spec bytes again
  Then the workload is declared and Running, not stopped and not "unchanged"

Scenario: Crash history does not carry over
  Given the deleted incarnation had recorded terminal crashes
  When the redeployed workload runs
  Then describe shows no last-terminated record from the old incarnation
```

**Acceptance criteria:**
- [ ] After completion a same-id deploy behaves as a first deploy: fresh restart budget, no old allocations, no inherited stop marker, no inherited crash facts (D8).
- [ ] During Deleting a same-id deploy is refused naming the state; nothing is written.
- [ ] No reconciler View entry or observation row of an earlier incarnation influences the next one, and no observation row is deleted by the delete (D15).
- [ ] The redeployed workload gets a new incarnation id and a spec generation that does not regress below one already issued.

**Technical notes:** OQ4 (incarnation scoping, target membership), OQ5 (generation reconciliation). **Dependencies:** US-WD-1. **KPIs:** K3.

### US-WD-3: Erase a workload's volumes with `--volumes`, and never hand the data to anyone

**Job:** J-OPS-008

**Elevator Pitch:**
- **Before:** Ana's `herdr-box` volume (40 GiB) can never be freed; stopping keeps it, and the pool only shrinks.
- **After:** Ana runs `overdrive workload delete herdr-box --volumes` and `overdrive workload describe herdr-box`; she sees `Deleting: volume reclaiming`, then `herdr-box was deleted`, with the pool's free space back; a redeploy attaches a new empty volume whose every block reads zero. Without `--volumes` the delete is refused with an error telling her to pass it.
- **Decision enabled:** Ana decides she can retire the box and hand the disk space to the next workload without data-leak worries, and cannot lose or strand the data by forgetting the flag.

**Problem:** A volume's data must never reach another workload (E2), a redeploy must not attach the old volume (E1), and a half-erased volume must not be attached by a surviving VMM (E3). Deleting the workload while leaving its volume detached would hide the volume (until #396 makes volumes listable), so the delete is refused without an explicit choice.

**Domain examples:**
1. Erase: `herdr-box` Running with a 40 GiB volume; `delete herdr-box --volumes`; the VM ends, the volume is erased and removed, then the workload is Deleted.
2. Refusal: `delete herdr-box` without `--volumes` is refused, the error says to pass `--volumes`, and nothing changes. `delete nightly-report --volumes` (no volume) deletes normally; the flag is a no-op.
3. Reuse of extents and inactive leftover: another workload's new 40 GiB volume reads zero where `herdr-box` held repositories; a killed `lvremove` that left `herdr-box`'s volume present but inactive is erased like any other. Another workload `scratch-pad`'s detached volume is never touched.

**UAT scenarios:**
```gherkin
Scenario: The volume is removed before the workload is reported deleted
  Given "herdr-box" is Running with a 40 GiB volume
  When Ana deletes "herdr-box" with "--volumes"
  Then describe shows Deleting with the volume reclaiming
  And describe reports it deleted only after the node reports the volume removed

Scenario: A delete without --volumes is refused for a workload with a volume
  Given "herdr-box" declares a 40 GiB volume
  When Ana deletes "herdr-box" without "--volumes"
  Then the verb refuses, the error says to pass "--volumes", and nothing changes

Scenario: --volumes on a workload without a volume changes nothing extra
  Given "nightly-report" has no volume
  When Ana deletes it with "--volumes"
  Then it is deleted as without the flag and no other workload's volume is touched

Scenario: A redeploy during erase is refused and attaches nothing
  Given "herdr-box" is Deleting with its volume reclaiming
  When Ana deploys "herdr-box"
  Then the deploy is refused naming the volume still reclaiming

Scenario: Erased extents never reach another workload
  Given "herdr-box" held non-zero data across its volume and was deleted with "--volumes"
  When another workload creates a volume that reuses its extents
  Then reading the whole new volume returns only zeros

Scenario: A present but inactive volume is erased
  Given a killed removal left "herdr-box"'s volume present but inactive
  When Ana deletes "herdr-box" with "--volumes"
  Then the volume is erased and the workload is reported deleted

Scenario: A delete accepted before a crash still erases the volume
  Given a delete of "herdr-box" with "--volumes" was accepted and serve then restarted
  When serve is running again
  Then the volume is erased without Ana repeating the verb
```

**Acceptance criteria:**
- [ ] Without `--volumes`, delete of a workload that has a volume is refused with an error naming `--volumes`; nothing changes. #396 lifts this refusal.
- [ ] With `--volumes`, only the deleted workload's own volumes are erased; no other workload's volume, attached or not, is touched. A workload with no volume: the flag is a no-op.
- [ ] The workload leaves Deleting only after the node reports the volume removed (E1); same-id deploy is refused until then (D8).
- [ ] Erase takes the exclusive claim, marks the volume `reclaiming` before erasing, zeroes the whole device, then removes it (E2); an inactive volume is an ordinary input.
- [ ] No erase is planned while the workload has a `Pending` or `Running` allocation (E3).
- [ ] The erase request (`--volumes`) survives a `serve` restart with the deletion revision; no reconciler erases any volume without a recorded delete request (R5).
- [ ] The reclaimed space is free in the pool afterwards.

**Technical notes:** the port has `ensure` and `claim_state` only; no list, zero, remove or `reclaiming` marker exists (`volume_backing.rs:92,119`). The LV name is derivable from the workload id, so the erase needs no volume discovery. This is a concurrent, crash-sensitive protocol (claim, erase, launch, crash): DESIGN carries a model-checked Quint specification and a pre-approval spike for erase time on a 40 GiB volume (`design.md`). **Dependencies:** US-WD-1; volume feature (#348, delivered); #396 lifts the refusal later. **KPIs:** K2, K5.

### US-WD-4: A deleted Service stops being served

**Job:** J-OPS-008

**Elevator Pitch:**
- **Before:** A Service whose declaration is withdrawn would keep its SERVICE_MAP entries pointing at dead backends and keep answering its mesh name.
- **After:** Ana runs `overdrive workload delete dns-resolver` and then `dig @<node-dns> dns-resolver.svc.overdrive.local`; she sees `NXDOMAIN`, and `bpftool map dump` shows no entry for the Service's VIP.
- **Decision enabled:** Ana decides clients can no longer reach the retired Service and its address can be reused.

**Problem:** A Service has a VIP, a frontend address `F`, listener facts, a `service_backends` row, dataplane entries and a DNS name. With the intent gone `ServiceLifecycle` hydrates empty and writes nothing, so the stale healthy row stands and the dataplane keeps it.

**Domain examples:**
1. Resolver: `dns-resolver` (VIP `10.96.0.7`, `F` `10.98.0.4`, listener UDP 53) is Running; Ana deletes it; the dataplane and the DNS name go.
2. With a Route: `api` has a Route `api.example.com`; the delete output names the Route and the Route stays declared (R3).
3. Stop is not delete: Ana stops `dns-resolver` instead; its listener facts and addresses stay (regression guard).

**UAT scenarios:**
```gherkin
Scenario: Dataplane entries are gone after the delete completes
  Given "dns-resolver" is Running and programmed in the dataplane
  When Ana deletes "dns-resolver" and it completes
  Then the service map, Maglev and reverse-NAT dumps hold no entry for its VIP

Scenario: The mesh name stops resolving
  Given "dns-resolver.svc.overdrive.local" resolves to its frontend address
  When the delete completes
  Then the lookup answers NXDOMAIN

Scenario: No stale healthy backend row survives
  Given "dns-resolver" had one healthy backend
  When the delete completes
  Then no backend row for the Service reports a healthy backend

Scenario: A Route that names the workload is reported and left declared
  Given a Route "api.example.com" references "api"
  When Ana deletes "api"
  Then the output names the Route and the route stays declared

Scenario: Stop keeps what delete removes
  Given "dns-resolver" is stopped
  Then its listener facts, VIP and frontend address are still held
```

**Acceptance criteria:**
- [ ] After completion no `SERVICE_MAP`, Maglev or `REVERSE_NAT_MAP` entry exists for the deleted Service's VIP, asserted with `bpftool map dump` on a real kernel (Tier 3) and through the sim dataplane (Tier 1).
- [ ] The Service's mesh name answers NXDOMAIN and the in-memory name index holds no entry for it.
- [ ] Listener facts are evicted only after the dataplane purge has landed.
- [ ] `job stop` still leaves facts, VIP and `F` held (D3 guard).
- [ ] Raw-TCP exposure of the Service disappears with it (no separate state).
- [ ] The delete output names every Route that references the workload, and none is removed (R3).

**Technical notes:** OQ1 (the withdrawal must not strand the purge). **Dependencies:** US-WD-1. **KPIs:** K2.

### US-WD-5: The VIP and frontend address come back, even through a failed release

**Job:** J-OPS-008

**Elevator Pitch:**
- **Before:** A deleted Service's VIP and mesh frontend address stay allocated for the node's lifetime; the release action cannot fire once the intent is gone.
- **After:** Ana deletes `dns-resolver`, then deploys `dns-resolver-v2`; she sees the Service Stable on the next free address and `overdrive workload describe dns-resolver` still `Deleting` if a release has not yet succeeded, then deleted once both addresses are free.
- **Decision enabled:** Ana decides the address pools are not slowly draining and a failed release will be retried without her.

**Problem:** The release needs the spec digest, which `read_job` loses once the intent is withdrawn (the deletion revision now keeps the last live revision readable); its marker lives in a View field fsynced before the release runs, so one failed allocator write is never retried.

**Domain examples:**
1. Normal: `dns-resolver` holds a VIP and `F`; both free at completion.
2. Injected failure: the allocator's durable delete fails once; the delete stays Deleting and finishes after the retry.
3. Redeploy then second delete: `dns-resolver` is deleted, redeployed with the same spec and deleted again; the second delete releases again (no stale "already released" digest).

**UAT scenarios:**
```gherkin
Scenario: Both addresses are free when the delete completes
  Given "dns-resolver" holds a VIP and a frontend address
  When Ana deletes it and it completes
  Then neither address is held by the allocators

Scenario: A failed release is retried until the address is free
  Given the allocator's durable delete fails on the first attempt
  When Ana deletes "dns-resolver"
  Then describe keeps showing Deleting
  And once the failure clears the VIP is free and describe reports it deleted

Scenario: Stop and restart never release
  Given "dns-resolver" holds a VIP and a frontend address
  When Ana stops it and then restarts it
  Then both addresses remain held

Scenario: A second delete after a same-spec redeploy releases again
  Given "dns-resolver" was deleted, redeployed with the same spec, and is Running
  When Ana deletes it again
  Then both addresses are free when it completes

Scenario: A serve restart mid-release still ends with both addresses free
  Given a delete of "dns-resolver" was accepted and serve restarted before release
  When serve is running again
  Then both addresses are free
```

**Acceptance criteria:**
- [ ] VIP and `F` are released on delete only; stop and restart release nothing (D3).
- [ ] The release is retried until the allocator reports the address free, decided from allocator state; no View field is an "already released" marker and `released_for_deletion` is deleted (D4).
- [ ] The release works from the digest of the last live revision, which the deletion revision keeps; no extra digest store.
- [ ] An injected allocator delete failure during a real `serve` + `deploy` + delete ends with the VIP free (Tier 1 through the allocator port), per #211.
- [ ] A restart of `serve` between withdrawal and release still ends with both addresses free (`F` is rebuilt from intent at boot, so its release cannot depend on the workload still being live; OQ3).

**Technical notes:** `ServiceVipView::assigned_vip(digest)` needs a digest, read from the last live revision; one mechanism must serve both VIP and `F` (#211 comment 3). Multi-node consistency of `F` is #388. **Dependencies:** US-WD-1, US-WD-4. **KPIs:** K2.

### US-WD-6: Delete at any moment, including mid-launch and across a serve restart

**Job:** J-OPS-008

**Elevator Pitch:**
- **Before:** A delete issued while a workload is still launching, waiting for capacity or for a volume claim has no defined result, and a `serve` restart halfway has no defined result either.
- **After:** Ana runs `overdrive workload delete herdr-box --volumes` while `describe` shows `Pending: waiting for a volume claim`, then restarts `serve`; she sees `Deleting` resume and then `herdr-box was deleted` with no further action.
- **Decision enabled:** Ana decides it is safe to delete whenever she wants and to restart the node without finishing the delete by hand.

**Problem:** The existing GC branch stops Running rows only and skips Pending and Draining ones; a launch that passed the volume claim check can race a reclaim and a control-plane crash (E3).

**Domain examples:**
1. In-flight launch: `herdr-box` is Pending behind a slow volume claim; Ana deletes; the launch is superseded and ends.
2. Restart mid-delete: serve restarts after the delete (with `--volumes`) was accepted and before the VM ended; after boot the delete completes, volume included.
3. Restart racing delete: Ana runs `workload restart herdr-box` and `workload delete herdr-box` together; the delete wins and the restart does not bring a new allocation up.

**UAT scenarios:**
```gherkin
Scenario: A delete during an in-flight launch supersedes the launch
  Given "herdr-box" has a Pending allocation waiting for its volume claim
  When Ana deletes "herdr-box"
  Then the launch ends, nothing is left Pending, and the workload is eventually reported deleted

Scenario: A serve restart at each stage does not strand the delete
  Given a delete of "herdr-box" was accepted
  When serve restarts after the allocation ended, then again during the volume reclaim
  Then after each restart the delete finishes without operator action

Scenario: A restart request on a Deleting workload is refused
  Given "herdr-box" is Deleting
  When Ana runs "overdrive workload restart herdr-box"
  Then the restart is refused naming the Deleting state

Scenario: Reclaim never overlaps a live launch
  Given a delete is accepted while a launch of "herdr-box" is passing the volume claim check
  When the control plane crashes and boots again
  Then no VMM opens a volume marked reclaiming and the delete completes
```

**Acceptance criteria:**
- [ ] A workload in any lifecycle state (Pending, waiting for capacity, waiting for a claim, Running, Draining, crash-backoff, stopped) is deletable and ends deleted.
- [ ] A `serve` restart at any point of the delete finishes it without the operator repeating the verb (D11); asserted by a seeded `overdrive-sim` invariant that prints the seed.
- [ ] Reclaim is not planned while a `Pending` or `Running` allocation exists (E3), including after a crash.
- [ ] `workload restart` and `deploy` on a Deleting id are refused naming the state.

**Technical notes:** DESIGN's `Lifecycle Gate Ownership` section applies (the delete gates the volume erase, the completion of the deletion and the address release). **Dependencies:** US-WD-1; interacts with US-WD-3. **KPIs:** K1, K4.

## `[REF]` Slice map (outcome-ordered; briefs in `slices/`)

| # | Slice | Outcome | Story | Learning hypothesis (disproves X if it fails) |
|---|---|---|---|---|
| 01 | `slice-01-delete-a-volume-less-job.md` (walking skeleton, ~3 days) | Ana deletes a Job and watches it go; describe then reports it deleted | US-WD-1 | A deletion revision plus `current` pointer makes Deleting observable and restart-safe on the existing reconciler primitives, with completion last |
| 02 | `slice-02-reuse-the-id.md` | The id is reusable as a first deploy | US-WD-2 | Incarnation scoping makes a deleted workload's rows and Views inert without deleting rows or pulling #320 in |
| 03 | `slice-03-erase-volumes-with-flag.md` (titled "Erase a workload's volumes with `--volumes`") | `--volumes` erases the workload's volumes; without it the delete is refused | US-WD-3 | E1-E3 erase is safe against a launch race and a crash, and a 40 GiB erase fits a bounded operation |
| 04 | `slice-04-stop-serving-a-deleted-service.md` | Dataplane, DNS and backends of a deleted Service are gone | US-WD-4 | Withdrawing the intent last does not strand the purge |
| 05 | `slice-05-return-the-service-addresses.md` | VIP and `F` come back, retried from allocator state | US-WD-5 | One digest source serves both allocators and survives a restart |
| 06 | `slice-06-delete-at-any-moment.md` | Delete is safe mid-launch and across a restart | US-WD-6 | The GC branch's Pending/Draining gap and the E3 crash sequence are closed |

**Priority rationale.** 01 first: it is the walking skeleton through real `serve` and the new verb, and it proves the deletion revision and `current` pointer carry a Deleting state that resumes after a restart. 02 second: cheap, and it makes the id clean for 03 to 05 (incarnation scoping). 03 third by learning leverage: the only irreversible-data outcome, a new port, a Quint obligation, and the slice most likely to be re-cut. Order re-checked after the rulings: unchanged; the orphan-volume reconciler is gone, so 03 is smaller than before. Slices 01-02 are volume-less; the feature does not ship before 03 lands the refusal, so no release can delete a volume-bearing workload unguarded. 04 then 05: independent of 03; 05 needs 04's purge order. 06 last because it hardens every earlier slice's stages; each earlier slice's acceptance already requires restart-safety for its own stage. 04 and 05 may swap with 03 if the user wants Services before volumes.

## `[REF]` Walking-skeleton strategy

Brownfield evaluation (Decision 2, "Depends"): `serve`, `deploy`, `stop`, `restart`, `describe`, the intent store and `WorkloadLifecycle` with its unreachable GC branch all exist and run in production. Missing: the verb and route, the revision history and `current` pointer with its deletion revision, and every owner-side teardown listed in the inventory. **The walking skeleton is slice 01**: delete a volume-less Job through real `serve` and the verb, thin and live. No horizontal prerequisite slice; slices 02-06 each thicken one outcome on the same path. Strategy: B (real local resources, real `serve`), with `Sim*` adapters only at port boundaries; the CLI-binary evidence is an EDD capture (tests never spawn the `overdrive` binary), the in-process lanes drive `commands::workload` and `run_server`.

## `[REF]` Driving ports

1. `overdrive serve` (composition root, `run_server`). 2. `overdrive deploy <SPEC>` (produces the workload). 3. The new delete verb `overdrive workload delete <id> [--volumes] [--detach]` and its operator route `DELETE /v1/workloads/:id` (R1, R2). 4. Existing `overdrive job stop`, `overdrive workload restart` and `overdrive workload describe` (state before and after; restart and deploy refusals during Deleting). 5. The IntentStore and ObservationStore ports for assertions, and `bpftool`/`dig` for the Tier 3 and EDD captures.

## `[REF]` Pre-requisites

- **#348 node-local volume**: delivered (closed). Slice 03 builds on `VolumeBacking`, the launch-path `ensure` and the boot probe (`lib.rs:3646`).
- **#351 reconciler-convergence-guarantees**: removed the local-backend path (ADR-0322); verified absent in `crates/`.
- **#320 / #337**: open, not a pre-requisite; R4 keeps observation-row space reclaim with #320.
- **#180** (revision history): this feature builds its items 1-3; the rest stays open. **#265** (audit): designed together with the deletion audit record.
- **#396** (volume object): a separate feature, not a pre-requisite; it lifts the no-`--volumes` refusal.
- **#366, #364, #388, #380, #355, #81, #269**: open, referenced under Scope limitations.
- Nothing in DIVERGE or DISCOVER: no prior waves for this feature.

## `[REF]` Out of scope

- Withdrawing one exposure, or one Route, while the Service keeps running (#380, #355).
- Pinning a workload with a volume to its node, and a delete reaching a volume on another node (#366); several volumes per workload (#364); growing a volume (#365).
- Cluster-consistent assignment and release of `F` across nodes (#388).
- **The volume as a first-class object** (`volume list`, `volume delete`, `volume prune`, naming and attaching volumes, erasing unattached volumes): GH #396. This feature erases only the deleted workload's own volumes, via `--volumes`.
- The operator-tunable history retention knob, `observed_generation` and rollout readers (#180 beyond items 1-3); the deletion audit's full design (#265) and actor attribution (#81).
- Reclaiming observation-row space; bounded growth of terminal rows for **live** workloads (#320, #337). This feature requires only that an earlier incarnation's rows never reach the next one (D15).
- Any automatic erase of a volume, including volumes left by a data-directory wipe (R5).
- Undelete, soft delete, a grace period or a backup before erase: irreversibility is the requirement, not a gap.
- The local-backend teardown items from the original #211 body (D5).
- Deleting a Schedule (the Schedule submit arm is rejected today, `handlers.rs:~340`); node deletion; operator authorization for delete (#81, #269).

## `[REF]` Outcome KPIs

Objective: an operator retires any workload with one verb and nothing it owned stays on the node.

| # | Who | Does what | By how much | Baseline | Measured by | Type |
|---|---|---|---|---|---|---|
| K1 | Ana, operator | Retires a deployed workload (Job, Service, workload with volume via `--volumes`) with the verb alone, no data-dir wipe or manual cleanup | 100% of the three shapes reach "deleted" with no further operator action, including across one `serve` restart | 0% (no path) | Tier 1 production-composition test through `run_server`; one EDD capture on native metal | Leading |
| K2 | Ana | Finds no residue of a completed delete | 0 residual items across: allocation, VMM, SERVICE_MAP/Maglev/REVERSE_NAT entries for the VIP, VIP held, `F` held, listener facts, `service_backends` healthy row, and (with `--volumes`) the volume LV | Every item survives today | Per-item assertions at the port that owns each (`bpftool map dump`, allocator ports, `lvs`) | Leading |
| K3 | Ana | Redeploys a deleted id and gets a first deploy | 100% of redeploys after completion show restart count 0, no old allocations, no inherited stop marker; 100% refused during Deleting | Not reachable | Acceptance tests; describe output | Leading |
| K4 | Ana | Sees an honest state throughout | 0 observation windows where the workload reads deleted (or its id deployable) while an allocation, volume being erased or address it owns is held | n/a | Seeded sim invariant over the delete trajectory (prints the seed) | Leading |
| K5 | Another workload | Never reads a deleted workload's data | 0 non-zero bytes across the whole of a volume created over reclaimed extents | n/a | Native-metal test reading the new volume end to end | Leading, safety |

K6 (safety): a delete never erases data the operator did not request. 0 volumes erased without `--volumes`; 0 volumes of another workload touched; 100% of volume-bearing workloads refused without `--volumes`. Measured by acceptance tests at the volume port (Leading, safety).

Guardrails (must not degrade): `job stop` and `workload restart` stay non-destructive (VIP, `F`, facts, volume held); existing stop-purge and restart tests stay green; boot time with an existing volume group is unchanged.
North star: K2. Hypothesis: we believe a Deleting lifecycle carried by a deletion revision and completed last, owner-side teardown and allocator-state-driven retry will let Ana retire a workload with one verb; we will know when K1 and K2 hold for all three shapes across a `serve` restart.

## `[REF]` Open DESIGN questions

Closed by the rulings (not DESIGN questions any more): the verb, the data-loss acknowledgment, Routes, the digest source (the deletion revision keeps the last live revision), Deleting visibility (the `current` pointer plus the deletion revision), orphan volumes. What remains is mechanism:

- **OQ1. Who drives teardown once `current` points at a deletion revision.** `managed_targets` is intents ∪ workloads named by `alloc_status` rows (`workload_lifecycle.rs:212`); a Deleting workload must stay a managed target until completion, and `ServiceLifecycle` hydrates empty for it and writes no empty row, so a stale healthy row and the SERVICE_MAP entry stand unless the deletion revision is a teardown input. Listener-fact eviction before the purge strands the slot; a missing `/kind` reads as Service. Completion (leaving Deleting) is last, after allocations, volume (with `--volumes`), VIP and `F`.
- **OQ3. `F` across a restart.** `F` is in memory, rebuilt at boot from the intent scan, gated on `mtls_worker.is_some()`; the VIP is persisted. A delete interrupted mid-teardown must still release both.
- **OQ4. Incarnation scoping.** How the incarnation id scopes observation rows and Views (key, field or both), what makes the reader ignore earlier incarnations, whether a Deleted workload remains in `managed_targets`; `ViewStore::delete` has no production caller and nothing prunes a vanished target. Align with #320 so one mechanism serves both.
- **OQ5. Generations.** Reconcile the new spec `generation` with the restart `/generation` key (monotone, never deleted today) so a redeploy's generation cannot regress below one issued (`issued_generation` in the View).
- **OQ6. Describe and verb surface.** Wire shape for Deleting and Deleted (today `describe_workload` `handlers.rs:761` and `alloc_status` `:1120` return 404 when the intent is absent), `job list` behaviour, how the verb streams progress (deploy streams NDJSON per kind), and the delete output that names Routes.
- **OQ7. Volume erase shape.** New port methods (zero, remove, mark), where `reclaiming` lives, the claim, how the `--volumes` request is recorded in the deletion revision and re-read after a restart, how the "has a volume" refusal reads the current spec, erase time for tens of GB and what bounds it (a hung `lvm` command is not aborted, per the volume feature-delta), whether a volume status row exists, and the Quint model for claim, erase, launch and crash (`design.md`, `testing.md` conformance).
- **OQ8. GC branch coverage.** It stops Running rows only; Pending and Draining are skipped (`workload_lifecycle.rs:~797-830`). In-flight launches need superseding (`supersede_workload_lane` already exists at `handlers.rs`).
- **OQ9. Audit record.** Shape and bound of the deletion audit record, designed with #265; the `unattributed` actor until #81. Authority itself (#81) is a recorded limitation, not designed here.
- **OQ10. History retention.** The fixed retention bound for revisions and how a deleted workload reads once its deletion revision is evicted (#180 owns the tunable knob).

## `[REF]` Scope limitations (DISCUSS inventory; the DESIGN table below supersedes it)

Each limitation names where it is pinned and the existing issue that tracks it.

| Limitation | Where pinned | Issue |
|---|---|---|
| Deleting a workload whose volume sits on another node, or after node loss, is not handled; Phase 1 is single-node | D2, US-WD-3 | #366 (open) |
| One volume per workload is erased | US-WD-3 | #364 (open) |
| A workload with a volume cannot be deleted without `--volumes`; volumes are not listable, nameable or erasable on their own | D14, US-WD-3 | #396 (open; lifts the refusal) |
| Spec history is kept under a fixed bound with no operator knob | D10, OQ10 | #180 (open) |
| Deletion audit actor is `unattributed` | D16 | #265, #81 (open) |
| `F` release is node-local; cross-node consistency | US-WD-5 | #388 (open) |
| Terminal rows of live workloads are not retired | Out of scope, R4 | #320, #337 (open) |
| Any client that reaches the operator endpoint can delete any workload | OQ9 | #81 (user-ruled open per operator-tcp-tunnel), #269 |
| A dangling Route is withdrawn only by `DELETE /v1/routes/:id`; no CLI verb | R3 | #355 (open) |
| Observation rows of deleted workloads are not reclaimed | D15 | #320, #337 (open) |
| Withdrawing one exposure while the Service runs | Out of scope | #380 (open) |

Each limitation above has an issue. DESIGN adds #397 (split from #180) and #398 (stuck delete, no volume pool); see the DESIGN limitations table. Proposed housekeeping, for the user: a comment on #211 recording the source corrections table (its text predates `/v1/workloads`, R-76 and ADR-0322), and a check of the "ADR-0220" citations in #320 and #337.

## `[REF]` Definition of Done (9 items)

1. Every story's UAT scenarios pass through real `serve` + `deploy` + the verb (D12).
2. All supporting tests pass: unit, proptest, seeded `overdrive-sim` invariants (seed printed), `Sim*`-port Tier 1 tests, `integration-tests` lane.
3. Real-kernel evidence for dataplane purge and volume erase on the native metal host (Tier 3); an EDD expectation for the CLI surface, captured and reviewed by a different agent.
4. Quint specification and conformance driver for the volume reclaim protocol (slice 03), checks recorded.
5. Placement declarations for every new integration test; no `.feature` files.
6. Docs: `website/content/docs` pages and a blog post, EDD captured first (`finalize.md`).
7. The volume feature-delta's entry contract E1-E3 is traced to a test each.
8. `released_for_deletion` is deleted; no hand-listed sibling-key set exists (D4, D10).
8a. The no-`--volumes` refusal, the `--volumes` no-op and the "never another workload's volume" property each have a test (D14, K6); the deletion revision, `current` pointer, incarnation scoping and audit record are covered (D10, D15, D16).
9. Reviewers: adversarial and subtractive review after each slice before the next (project practice).

## `[REF]` Definition of Ready validation

| DoR item | US-WD-1 | US-WD-2 | US-WD-3 | US-WD-4 | US-WD-5 | US-WD-6 |
|---|---|---|---|---|---|---|
| Problem in domain language | PASS | PASS | PASS | PASS | PASS | PASS |
| Persona specific (Ana, herdr-box / dns-resolver) | PASS | PASS | PASS | PASS | PASS | PASS |
| 3+ domain examples, real data | PASS | PASS | PASS | PASS | PASS | PASS |
| 3-7 UAT scenarios | PASS (5) | PASS (4) | PASS (7) | PASS (5) | PASS (5) | PASS (4) |
| AC derived from UAT | PASS | PASS | PASS | PASS | PASS | PASS |
| Right-sized | FLAG: ~3 days; DESIGN may split revision substrate | PASS | FLAG: Quint obligation; DESIGN may split | PASS | PASS | PASS |
| Technical notes / constraints | PASS | PASS | PASS | PASS | PASS | PASS |
| Dependencies tracked | PASS | PASS | PASS (#396 named) | PASS | PASS | PASS |
| Outcome KPIs | PASS | PASS | PASS | PASS | PASS | PASS |
| `job_id` (J-OPS-008) and Elevator Pitch | PASS | PASS | PASS | PASS | PASS | PASS |

**DoR status: PASSED for the stories; R1-R5 are decided, so no ruling blocks handoff to DESIGN.** The per-wave peer review was not run (optional); the mandatory consolidated review fires at the end of DISTILL.

## `[REF]` Wave decisions summary

- D1-D16 locked above; R1-R5 decided by the user, 2026-12-06. Walking skeleton: brownfield, slice 01.
- Scope Assessment: PASS with a cross-cutting flag.
- Upstream changes: none (no DISCOVER/DIVERGE). Source corrections above are corrections to the issue text, not to a prior wave.
- Risks: no validated job (minted from issue and code); the #320 boundary (observation rows left in place, D15); a volume stranded if a user bypasses the refusal (none known; #396 lifts it deliberately); erase time for large volumes; a delete interrupted at any stage (D11); J-OPS-003's text still names #211 as the unserved verb and is unchanged.

---

# DESIGN (Morgan, 2026-12-06) — decisions DD-1 to DD-9 accepted

> Status: **Accepted (2026-12-06, user approval of DD-1 to DD-9)**. Paradigm: object-oriented, ports-and-adapters (CLAUDE.md). Style: the existing modular monolith; this design adds no crate and no process. ADRs 0381-0389 each record one decision; this section pins the interface contracts they link to.

## `[REF]` User approval

**User approval (2026-12-06): DD-1 to DD-9 approved as recommended** (ADR-0381 to ADR-0389 and the DD-9 interface contract). Rulings:

- **DD-7:** the persistent `reclaiming` marker from #211's entry contract E2 is dropped. Approved deviation from E2 (see Changed assumptions).
- **DD-9:** both small additions are kept: `tunnel_workload` refuses a Deleting id, and the gateway answers `ServiceAbsent` for a head that is not `Declared`. The US-WD-1 acceptance criterion "`overdrive job list` no longer lists it" is struck (`job list` is unwired); see Changed assumptions.
- **V-WD-1** (`BLKZEROOUT` throughput): skipped; it affects only how long Deleting lasts.
- **Issues:** #180 was split; its items 1 to 3 are now **#397**. New issue **#398** ("Cancel or force a workload delete that cannot complete (stuck volume erase, no volume pool)") covers the stuck-delete and `PoolUnavailable` limitations. History retention fixed at 12: #180 (the operator knob), already tracked.

## `[REF]` Premise re-check against the code (design.md § "Ground the premise")

Every state the design handles has a production producer: `POST /v1/workloads`, `stop_workload`, `restart_workload`, the new `DELETE /v1/workloads/:id` and the `WorkloadLifecycle` tick (see the premise table above). Findings that change the DISCUSS inputs:

| DISCUSS statement | Code today | Effect on the design |
|---|---|---|
| "`overdrive job list` no longer lists it" (US-WD-1 AC, UAT, elevator pitch) | `JobCommand::List` is declared and **not wired**; there is no list route (`main.rs` falls to "command not yet wired"; `lib.rs:5100-5110`) | The AC cannot be checked. Struck (user approval, DD-9). No list verb is added. |
| "`workloads/<id>/kind` read by teardown" | An absent kind reads as Service (`workload_lifecycle.rs` `read_workload_kind`) and submit writes body then kind as two operations | DD-2 makes create one guarded transaction, which also closes a partial-create window that today misreads a Job as a Service. |
| "VIP release needs the digest, which `read_job` zeroes" | `read_job` returns `None` for the digest exactly when the body is absent; no production code withdraws a body | Under DD-1 the body stays until completion, so the digest is always readable while a release is owed. |
| "ServiceLifecycle hydrates empty for a withdrawn workload" | True only if the body is absent | Under DD-1 the body is present throughout Deleting, so `ServiceLifecycle` and `ServiceMapHydrator` purge through their existing stop path; only a new fact set (below) is added. |
| Lane exclusivity | `LaneTable` is keyed by `TargetResource` alone (`reconciler_runtime.rs:175-196`), not by (reconciler, target) | A second reconciler on `workload/<id>` would replace WL's lane token and break `supersede_lane`. Rejected alternative in DD-5. |

## `[REF]` Design decisions (accepted 2026-12-06; each is one ADR)

| ID | Decision | ADR | Alternatives rejected |
|---|---|---|---|
| DD-1 | A workload's lifecycle is an **immutable revision lineage plus a head** (`workloads/<id>/current`, `workloads/<id>/revisions/<hash>`); phases `Declared / Deleting / Deleted`. The head persists as a tombstone; history rows are bounded (12). **The declaration (body and live siblings) stays through Deleting and is removed with the head's move to `Deleted`**, the last step (its own ADR, 0389). | 0381, 0389 | Remove the body at delete (every reader needs a withdrawn-spec fallback; OQ1 pain); a bare `deleting` sentinel with no lineage (contradicts R4) |
| DD-2 | Lifecycle transitions are **conditional transactions**: `TxnOp::Require { key, expected }` aborts the whole batch with `TxnOutcome::Conflict`. Create, stop, restart, delete and completion each carry a `Require` on the head. | 0382 | In-process per-workload mutex (breaks under the HA store); stamping `/stop` with an incarnation (leaves strays) |
| DD-3 | **Two counters stay two**: the spec generation (head, one per revision) and the restart generation (`/generation`, ADR-0073). `/generation` is removed at completion and restarts at 0 for a new incarnation; allocation ledgers are keyed by allocation id, so no regression is observable. | 0383 | Fold restart into the head now (rewrites the accepted restart path); never delete `/generation` (violates D10) |
| DD-4 | **Incarnation = `{ id, alloc_floor }` in the head.** A row belongs to the current incarnation iff its allocation index is at or above the floor; completion raises the floor above every row of the deleted incarnation. Views are inert (alloc-keyed), not reset or deleted; no row is deleted. | 0384 | `incarnation` field on `AllocStatusRow` and every row family (envelope bump, stamping at every writer); reset or delete Views (needs a pruning mechanism nobody calls) |
| DD-5 | **`WorkloadLifecycle` drives teardown** in a Deleting branch (pure planner `plan_teardown`), stages decided from observed state, ending in `Action::CompleteWorkloadDeletion`. Pending launches end through the existing lane supersession; Pending/Draining rows are waited on, not stopped. | 0385 | A new `workload-deletion` reconciler (lane clobber on the shared target; a second allocation authority) |
| DD-6 | **Address release is decided from allocator state**, retried with pacing until the allocator reports free: VIP (digest = `spec_digest` of the declared revision's intent), and the service frontend (frontend `F` and listener facts together, one new action, after the dataplane purge). `released_for_deletion` and `service_vip_release_emission` are deleted. | 0386 | Keep an act-once View marker (the defect #211 names); persist `F` (not needed: rebuilt from the body, which still exists) |
| DD-7 | **Volume erase** through two new `VolumeBacking` methods (`presence`, `reclaim`): activate if inactive, take the kernel exclusive claim, zero the whole device, release, `lvremove`. **No persistent `reclaiming` marker** (the one deviation from the literal E2 text, below). The `--volumes` request lives in the deletion revision; without it a workload that declares a volume is refused. | 0387 | A `reclaiming` LV tag with an `ensure` refusal (guards an unreachable state); a `VolumeStatus` observation row and `volume-lifecycle` reconciler (ADR-0318's kept shape: two more owners for no reachable failure) |
| DD-8 | The **deletion audit record is the `DeletionRequested` revision** (actor `Unattributed`, request time, `--volumes`, the declared revision) plus the head's `deleted_at`, retained under the history bound, fields chosen to be the #265 occurrence payload. | 0388 | A separate audit key family now (second bounded store with the same facts); wait for #265 (R4 requires the record now) |
| DD-9 | **Wire and CLI surface**: `DELETE /v1/workloads/:id?volumes=bool`; outcomes `Accepted / AlreadyDeleting / AlreadyDeleted`; NDJSON progress; `lifecycle` on the alloc-status response so a deleted workload describes as deleted (200), never 404; 409 `workload_deleting` and `volume_requires_flag`. | none (interface contract, below) | 404 for Deleted; a separate "describe deleted" route |

### Changed assumptions (design.md: state meanings)

| Superseded text | Now |
|---|---|
| D10 / US-WD-1 AC: "delete removes the non-revision live keys" at the delete call | The live keys (body, `/stop`, `/kind`, `/generation`, any other sibling) are removed in the **completion** transaction, decided structurally by `IntentKey::is_lineage_key`. During Deleting they remain, so every existing reader keeps working and the id stays held. E1 ("intent removed only after the node reports the volume removed") is now literally true. |
| D6 / E2: "mark the volume `reclaiming` before erasing" | No persistent marker (DD-7). The failure E2's marker guarded (a surviving writer attaching a half-erased volume) is closed by E3, by the kernel claim held across the zero pass, and by boot reclamation preceding any tick (A3, A4). Approved deviation from E2 (user ruling 2026-12-06, DD-7). |
| D15: "incarnation id scopes observation rows and Views" | The scope is the head's alloc floor (DD-4); Views need no scoping because their entries are keyed by allocation id. |
| ADR-0073 / the DISCUSS inventory: `workloads/<id>/generation` is "monotone by design, never deleted" | The restart counter is removed with the other live siblings in the completion transaction and starts at 0 for a new incarnation (DD-3). Nothing reads an old value: the ledgers it is compared with are keyed by allocation id. The "never deleted" sentence in `rust.md` § key-prefix precedent describes the pre-deletion system. |
| US-WD-1 AC "`overdrive job list` no longer lists it" | Struck: not measurable, the verb is unwired (user ruling 2026-12-06, DD-9). |

## `[REF]` Reuse Analysis (default EXTEND)

Contract shape per component: **P** pure (return-only), **B** bounded-change (declared mutation set), **U** unbounded-preservation must return a plan.

| Existing component | Overlap | Verdict | Justification and contract |
|---|---|---|---|
| `IntentStore::txn` / `TxnOp` (`intent_store.rs:77-135`) | atomic multi-key writes | **EXTEND** (`Require`) | `Put/Delete/IncrementU64` cannot express check-and-act across keys (`rust.md` § atomic). **B**: no write if any `Require` fails. Assertion: concurrency acceptance test on `LocalIntentStore` (N racing transitions, exactly one commits). |
| `IntentKey`, `scan_workload_intents` (`aggregate/mod.rs:1712-1930`) | key family | **EXTEND** | Adds head/revision constructors and `is_lineage_key`. The canonical classifier already excludes `/`-bearing suffixes, so `current` and `revisions/*` are invisible to every scan. |
| `WorkloadIntent` codec (`archive_for_store`, `spec_digest`) | spec bytes, digest | **REUSE** | The Declared revision stores the archived intent; the allocator digest is `spec_digest` of that intent. The revision's own key hash is a different value (below). |
| `WorkloadLifecycle` (`workload_lifecycle.rs`) | allocation ending, GC branch, VIP release gate | **EXTEND** | Deleting branch + planner; removes `service_vip_release_emission` and `released_for_deletion`; scopes rows by the floor. **P**: `reconcile` stays pure; `plan_teardown` is pure. |
| `ServiceLifecycle`, `ServiceMapHydrator` | backend row purge, dataplane purge | **REUSE** (+ one EXTEND) | The stop path already purges once allocations end, because the body stays (DD-1). EXTEND: hydrator `managed_targets` enumerates `service_backends` rows only while a listener fact exists, so evicted services stop producing a `desired.unresolvable_proto` warning each pass. |
| `PersistentServiceVipAllocator::release`, `Action::ReleaseServiceVip` | VIP release | **REUSE** | Idempotent durable delete; only the emitter changes (DD-6). |
| `FrontendAddrAllocator::release`, `ListenerFactStore::remove_workload` | in-memory releases, no production caller | **EXTEND** (executors + actions) | Idempotent in-memory removes; one action (`ReleaseServiceFrontend`) so the planner stays pure. |
| `VolumeBacking` / `LvmVolumeBacking` / `SimVolumeBacking` | volume port | **EXTEND** | Adds `presence`, `reclaim`; the `lvs`/`run_until` plumbing, the `O_EXCL` claim open and the dm-node derivation are reused. |
| `VmDriver::attach_volume` | launch-path claim wait | **REUSE** | Untouched. No launch is planned while Deleting. |
| `submit/stop/restart/alloc_status` handlers | lifecycle entry points | **EXTEND** | Guarded transactions, the Deleting refusal, `lifecycle` field. |
| `supersede_workload_lane` | cancel an in-flight launch | **REUSE** | The delete handler calls it exactly as stop and restart do. |
| Boot reclamation (`vm_reclamation_boot`) | ends `Pending` rows (`LaunchLostWithControlPlane`), kills stray VMMs | **REUSE** | Runs before the convergence loop (`lib.rs` boot order); the Deleting branch relies on it (A4). |
| `ObservationStore` | rows | **REUSE, unchanged** | No delete method is added (D15; #320 owns reclaim). |
| `ViewStore::delete` | prune a retired View | **not used** | Views are inert (DD-4); no caller is created. |
| New reconciler `workload-deletion` | teardown owner | **REJECTED** | "No existing alternative" does not hold: WL already owns allocation ending and the lane. A new reconciler on `workload/<id>` clobbers WL's lane token; on another target namespace it needs a new canonical prefix and would still read WL's rows. |
| New `VolumeStatus` row + `volume-lifecycle` reconciler (ADR-0318's kept shape) | volume state | **REJECTED** | The pool's own report (`lvs`) is the only truth about the volume (volume feature-delta); a row would be a second copy. |
| `AllocationId` suffix grammar | attempt index | **EXTEND** | `alloc_attempt_index` moves from the reconciler crate to `AllocationId::attempt_index` so every reader applies one floor predicate. |

## `[REF]` Contract shapes and the D13 oracle

| Component | Shape | Declared mutation set (universe) and assertion |
|---|---|---|
| Lifecycle handlers (submit, stop, restart, delete) | **B** | Each transition's writes are the row in the head-transition table; universe = every key under `workloads/<this id>/` plus this id's allocator entries; assertion = key-set diff after each call equals the table row. |
| `plan_teardown`, `remaining_stages` | **P** | return-only; property tests (idempotent re-plan, no re-emission of a satisfied stage). |
| `ReleaseServiceVip`, `ReleaseServiceFrontend` executors | **B** | remove this workload's VIP entry / `F` / listener facts only; universe = all allocator entries and facts; assertion = set difference is exactly this workload's. |
| `ReclaimWorkloadVolume` / `VolumeBacking::reclaim` | **B** | one logical volume (`ovd-<hash(id)>`); universe = every LV in the pool; assertion = LV list diff is that one name (Tier-3 `lvs`; `SimVolumeBacking` pool map in Tier 1). |
| `CompleteWorkloadDeletion` executor | **B** | writes the head; deletes the body and non-lineage siblings of this id; evicts revision rows of this id only; universe = the intent store; assertion = key diff limited to `workloads/<this id>/…`. |
| `ServiceLifecycle`, hydrator | unchanged shapes | the hydrator's `managed_targets` change is a read. |
| Read ports (`VolumeFacts`, `FrontendAddrView`, existing views) | **P** (no write method) | n/a |

**D13 (deleting one workload touches nothing owned by another)** is an unbounded-preservation property: universe = every other workload's head, body, siblings, revision rows, allocator entries, listener facts, `F`, dataplane entries, in-scope observation rows, and every LV other than this workload's. Oracle: a two-workload production-composition test (`run_server`, deploy two Services, one with a volume, delete one) asserts before/after set equality over that universe at each stage and at completion (Tier 1 through the ports; Tier 3 adds `lvs` and `bpftool map dump`).

## `[REF]` Interface contracts (pinned; internal structure is the crafter's)

### Lineage types (`overdrive-core`, new module `aggregate::lineage`)

```
IntentKey::for_workload_head(&WorkloadId) -> IntentKey                  // workloads/<id>/current
IntentKey::for_workload_revision(&WorkloadId, &ContentHash) -> IntentKey // workloads/<id>/revisions/<lowercase hex>
IntentKey::workload_revision_prefix(&WorkloadId) -> IntentKey           // workloads/<id>/revisions/
IntentKey::is_lineage_key(&self) -> bool    // true for `current` and `revisions/*` under workloads/<id>/; false for the body and every other sibling

pub struct AllocFloor(u32);                  // newtype; Display/FromStr/serde per rust.md
impl AllocFloor { pub const ZERO: Self; pub fn owns(&self, id: &AllocationId) -> bool;
                  pub fn raised_above(self, rows: impl Iterator<Item=&AllocationId>) -> Self }
impl AllocationId { pub fn attempt_index(&self) -> Option<u32> }          // the `alloc-<workload>-<N>` suffix

pub struct Incarnation { pub id: u64, pub alloc_floor: AllocFloor }
pub enum LifecyclePhase { Declared, Deleting, Deleted { deleted_at: UnixInstant } }   // as_str on the enum
pub struct WorkloadHead { pub generation: u64, pub revision: ContentHash,
                          pub phase: LifecyclePhase, pub incarnation: Incarnation }
pub enum WorkloadRevisionBody {
    Declared { intent: Bytes },                                           // WorkloadIntent::archive_for_store output
    DeletionRequested { declared: ContentHash, request: DeletionRequest },   // `declared` = the Declared revision's key hash
}
pub struct WorkloadRevision { pub generation: u64, pub body: WorkloadRevisionBody }
pub struct DeletionRequest { pub actor: DeletionActor, pub requested_at: UnixInstant, pub volumes: bool }
#[non_exhaustive] pub enum DeletionActor { Unattributed }                 // #81 adds the attributed variant
pub const WORKLOAD_REVISION_RETENTION: usize = 12;                        // #180 owns the tunable
```

Persistence: head and revision are rkyv-persisted, each in a `VersionedEnvelope` (ADR-0048, V1, golden-bytes fixture each); the head's `generation` is monotone for the life of the id (the head is never evicted). **Revision identity:** a revision's key hash is the SHA-256 of its own archived `WorkloadRevision` bytes (generation included), so two Declared revisions of byte-identical specs (delete, then redeploy the same file) are distinct rows and a row is never rewritten. The VIP digest is `spec_digest` of the Declared revision's intent, read from that row (the body holds the same intent). Eviction removes the lowest-generation rows beyond the bound in the same transaction as any append (create, delete and completion alike); it never removes the row the head names or the Declared revision a `DeletionRequested` row names. Pre-existing bodies without a head are not supported: the single-cut greenfield rule applies (delete the data directory), as for rkyv envelopes.

Behavior contract (head transitions; every one is one `txn` led by `Require { head key, expected: <bytes read> }`):

| Transition | Writes (same txn) | Precondition |
|---|---|---|
| create (no head) | body, kind, head `{generation 1, phase Declared, incarnation {id 1, floor ZERO}}`, Declared revision | `Require(head == None)` |
| create (head Deleted) | body, kind, head `{generation+1, Declared, incarnation {id generation+1, floor = head's floor}}`, Declared revision, eviction beyond the bound | `Require(head == read bytes)` |
| same bytes, head Declared | none (`Unchanged`) | |
| other spec, head Declared | none (409 `conflict`, as today) | |
| submit, stop, restart, tunnel, head Deleting or Deleted | none (409 `workload_deleting` while Deleting; stop/restart/tunnel on Deleted answer 404 `not_found`, as for any undeclared id) | |
| delete (head Declared) | `DeletionRequested` revision, head `{generation+1, revision = the deletion revision's hash, Deleting, same incarnation}`, eviction beyond the bound | `Require(head == read bytes)` |
| delete (head Deleting) | none (`AlreadyDeleting`, whatever `volumes` the repeat carries; the first request's value stands and is reported) | |
| delete (head Deleted) | none (`AlreadyDeleted`) | |
| stop (head Declared) | `/stop` | `Require(head == read bytes)`, `Require(/stop == None)`; `/stop` present at the read decides `AlreadyStopped` with no transaction; a `Conflict` re-reads and re-decides, so two concurrent stops report `Stopped` once |
| restart (head Declared) | as today (`IncrementU64` `/generation`, delete `/stop`) | additionally `Require(head == read bytes)` |
| complete (head Deleting) | head `{generation+1, revision unchanged (still the deletion revision), Deleted { deleted_at }, incarnation {same id, floor raised}}`, delete body and every non-lineage sibling of the id (scan classified by `is_lineage_key`), eviction beyond the bound | `Require(head == read bytes)` |

`TxnOp::Require { key: Bytes, expected: Option<Bytes> }`: every `Require` is evaluated against the state visible when the write transaction begins, before any write; one failure returns `Ok(TxnOutcome::Conflict)` with no write and no watch event. An empty-batch `Require` set commits as before. Callers never retry blindly: on `Conflict` the handler re-reads and re-decides (a second conflict returns 409 `conflict`). The `txn` rustdoc and the restart handler's "no Conflict path" comment change with it. This is the first producer of `TxnOutcome::Conflict` (ADR-0073 noted it unproduced).

### Actions (`overdrive-core::reconcilers::Action`, three new variants)

```
ReleaseServiceFrontend { workload_id: WorkloadId, correlation: CorrelationKey }   // FrontendAddrAllocator::release(<id>.svc...) and ListenerFactStore::remove_workload; both in-memory, idempotent
ReclaimWorkloadVolume  { workload_id: WorkloadId, correlation: CorrelationKey }   // VolumeBacking::reclaim
CompleteWorkloadDeletion { workload_id: WorkloadId, deletion: ContentHash, correlation: CorrelationKey }
```
`Action::ReleaseServiceVip { spec_digest, correlation }` is unchanged. `CompleteWorkloadDeletion` executor: read the head; if phase is not Deleting or `head.revision != deletion`, no-op `Ok`; otherwise compute `next floor = floor.raised_above(rows of this workload)` from the observation store at execution time and commit the completion transaction. It re-checks only the head, by design (nothing re-acquires while Deleting; every stage was re-decided on the tick that emitted it). Correlation keys derive from `(workload, deletion hash, purpose)` so a re-emitted action is the same effect.

### `VolumeBacking` additions (`overdrive-core::traits::volume_backing`)

```
enum VolumePresence { Absent, Present, PoolUnavailable }
trait VolumeFacts { async fn presence(&self, workload: &WorkloadId) -> Result<VolumePresence, VolumeBackingError>; }   // read-only hydration port
trait VolumeBacking: VolumeFacts { /* ensure, claim_state as today */
    async fn reclaim(&self, workload: &WorkloadId) -> Result<(), VolumeBackingError>; }
VolumeBackingError::Held { workload }     // new variant: the kernel claim is held by another opener
VolumeOperation::{Zero, Remove}           // new variants (appended)
```
Contract. `presence`: from the pool's own report (`lvs`), never a device node; a present-but-inactive volume is `Present`; `PoolUnavailable` is returned only by the unit `NoVolumePool` composed when no pool partition is found (so a node without a pool never reports a volume `Absent` that it cannot see). `reclaim` (idempotent; the one volume's blocks only): preconditions none beyond the pool being composed; **postcondition on `Ok`: the volume is absent from the pool's report and every block of the extents it held read zero before the extents were released**. Edge cases: absent → `Ok`, no effect; present-inactive → activated first; the exclusive claim held by anyone else → `Err(Held)` with no zeroing and no removal; a failed lvm step → `Err(PoolCommand { operation })`; a crash at any point leaves the volume present (or absent) and the next call restarts from the beginning (the whole device is re-zeroed; no progress is persisted). Observable invariants: no extent is released unzeroed; the claim is held from before the first zero range until after the last; while it is held no other opener can open the device exclusively (K1). `SimVolumeBacking` models presence, the claim holder, a dirty/zero flag per volume and removal; the paired Tier-3 test proves the host adapter reports the same facts. `VolumeFacts` is implemented by both adapters and by a unit `NoVolumePool` (always `PoolUnavailable`, never `Absent`) when no pool is composed. A planner property test and the Tier-1 production-composition test cover: spec declares a volume, `--volumes` given, no pool composed, so the stage never satisfies and the workload never completes.

Mechanism bound (kernel facts, `path:line @ v7.0`, read in `vendors/linux`): the host adapter opens the dm node `O_RDWR|O_EXCL` (`block/fops.c:656-659,682-683`, `block/bdev.c:558-568,608-610`: a second exclusive open gets `EBUSY`), zeroes with `BLKZEROOUT` in bounded ranges (`block/ioctl.c:224-251`: needs write mode, 512-byte alignment, passes `NOUNMAP|KILLABLE`, no `NOFALLBACK`; `block/blk-lib.c:285-289,312-324`: falls back to explicit zero-page writes, so success means every byte of the range reads zero; `dm-linear.c:61-64` forwards write-zeroes), releases the fd, then `lvremove -f` (`drivers/md/dm.c:371-372`, `dm-ioctl.c:998-1010`: a dm device with `open_count > 0` is not removed, `EBUSY`; a concurrent probe can briefly hold it, so `Err` is retried by the planner's pacing, never by an in-adapter loop). Each lvm command has its own deadline (the existing `run_until`); a zero range is one blocking ioctl and carries none; the whole erase has no wall bound by design (it is size-proportional). Bound and exposure: a hung block device, an undrained dead-VMM claim or a persistent lvm failure leaves the id in Deleting at stage `ErasingVolume`, visible in describe and in the stream; there is no cancel or force path (the appliance has no operator, and a forced removal would break the zero-before-release postcondition). It is the existing "a hung lvm command is not aborted" exposure plus a new limitation, tracked as #398. Shutdown cancels at a range boundary (cooperative flag; `rust.md` § abort) and the next boot re-runs `reclaim` from the start.

### Hydration ports (`HydrationContext`, two new read-only ports; each has a `Sim`/in-memory impl)

```
trait FrontendAddrView { fn frontend_of(&self, name: &MeshServiceName) -> Option<Ipv4Addr>; }  // impl on FrontendAddrAllocator (in-memory, deterministic: the real type serves DST)
volumes: &dyn VolumeFacts
```
Existing ports reused as read inputs: `ServiceVipView::assigned_vip(digest)`, `ListenerFacts::fact_for(service_id)`, `ProgrammedServiceView::programmed_fingerprint(frontend)`, `ObservationStore::{alloc_status_rows, service_backends_rows}`.

### The Deleting branch of `WorkloadLifecycle` (behavior; the planner is internal)

`hydrate_desired` reads the head. Phase `Deleting` hydrates `desired.job = None` (the workload is withdrawn for placement: nothing is placed, nothing restarts, the budget is untouched) and carries the `DeletionRequest` and the declared spec (kind, listeners, declared volume, digest). `hydrate_actual` filters this workload's rows with `head.incarnation.alloc_floor.owns` and reads the facts below. `reconcile` emits, in this order of prerequisites, and every emission is re-decided each tick from observed state (nothing persists "done"):

| Stage | Satisfied when (observed) | Emits while unsatisfied | Prerequisite |
|---|---|---|---|
| `EndingAllocations` | no in-scope row is `Pending`, `Running` or `Draining` | `StopAllocation { Stopped{SystemGc} }` for each `Running` row (the existing GC arm). `Pending` and `Draining` rows emit nothing: a `Pending` row ends through lane supersession or boot reclamation, a `Draining` row through the worker | none |
| `PurgingService` (Service kind) | for every declared listener's `ServiceId`: the `service_backends` row is absent or has no backends, **and** `programmed_fingerprint` is `None` | nothing (`ServiceLifecycle` and `ServiceMapHydrator` converge; WL waits) | `EndingAllocations` |
| `ReleasingAddresses` | `fact_for` is `None` for every listener, `frontend_of(<id>.svc…)` is `None`, `assigned_vip(digest)` is `None` | `ReleaseServiceFrontend` (while a fact or `F` is held), `ReleaseServiceVip` (while the VIP is held) | `PurgingService` |
| `ErasingVolume` (applies iff `request.volumes` and the declared spec declares a volume) | `presence == Absent` | `ReclaimWorkloadVolume` while `Present`; nothing for `PoolUnavailable` (the stage stays unsatisfied: a workload whose volume the node cannot see is never completed) | `EndingAllocations` |
| completion | all applicable stages satisfied | `CompleteWorkloadDeletion { deletion }` | all |

Pacing (inputs only): for the stages that emit an action the View carries `attempts` and `last_attempt_at` per action; the retry deadline `last_attempt_at + backoff_for_attempt(attempts)` is recomputed each tick and `next_evaluation_at` returns it, so a failing allocator write or reclaim is not re-emitted at tick cadence. The stages that only wait (`EndingAllocations`, `PurgingService`, the erase while a claim is held) are woken by the existing `AllocStatus` interest and otherwise by the 30 s resync pass (ADR-0084): each such stage can add up to one resync period (30 s) of latency; no new timer or poll is added. No View field records "released" or "erased". `managed_targets` keeps a workload whose head is `Deleting`; it drops a workload whose head is `Deleted` from the rows-derived half. `interests()` is unchanged. The pure function `remaining_stages(&DeletionFacts, &DeletionRequest) -> Vec<TeardownStage>` is the single decider of "what is left" for both the planner and the describe/stream surfaces.

### Operator surface (DD-9)

```
DELETE /v1/workloads/:id?volumes=<bool>           (default false)
  Accept: application/json  -> DeleteWorkloadResponse { workload_id, outcome: DeleteOutcome, volumes: bool, routes: Vec<String> }
  Accept: application/x-ndjson -> stream of DeleteEvent (tag "event", snake_case):
      accepted { workload_id, volumes, routes }
      progress { remaining: Vec<TeardownStage> }       // on every change; the same value describe shows
      deleted  { workload_id }                          // terminal
DeleteOutcome   { Accepted, AlreadyDeleting, AlreadyDeleted }
TeardownStage   { EndingAllocations, PurgingService, ReleasingAddresses, ErasingVolume }
```
`volumes` in the response is the value recorded by the first accepted request. Errors (kebab/snake codes in `ErrorBody.error`): 404 `not_found` (never declared; the message lists the declared ids); 409 `volume_requires_flag` (declared volume, no `volumes=true`; the message names `--volumes`); 409 `workload_deleting` (submit, stop, restart and tunnel on a Deleting id; carries whether the volume is still being erased); 409 `conflict` (a second lifecycle conflict); 400 malformed id. A repeat delete never errors on a differing `volumes`. `routes` lists every Route whose `service_listener.service` is this workload, read from the `public-ingress/route-set` row; none is withdrawn (R3). Disconnecting from the stream never cancels the delete.

`GET /v1/allocs?job=<id>` gains `lifecycle: WorkloadLifecycleBody` (tag `state`, snake_case): `declared`; `deleting { requested_at, volumes, remaining: Vec<TeardownStage> }`; `deleted { deleted_at }`. For a Deleted workload the call returns 200 with that body and no rows (the head, not the body, answers the call), instead of 404; a never-declared id still returns 404. `GET /v1/workloads/:id` is unchanged (Deleting returns the spec; Deleted returns 404 `not_found`).

CLI: `overdrive workload delete <id> [--volumes] [--detach]` (new `WorkloadCommand::Delete`); `ApiClient::delete_workload`, `delete_workload_streaming`; `render::workload_delete_*`; exit status non-zero for every error above.

### Other consumers of a Deleting workload (part of DD-9, approved; each prevents a reachable failure)

`tunnel_workload` refuses a Deleting id (409 `workload_deleting`) instead of opening a session into a VM being killed. The public-ingress frontend resolver (`gateway/frontend.rs` `IntentServiceFrontendResolver`) answers `ServiceAbsent` for a workload whose head is not `Declared`, so new connections are refused cleanly during Deleting instead of reaching a purged VIP and, after release, `ServiceVipUnavailable`. Route admission is unchanged (R3 leaves Routes declared; the resolver already answers `ServiceAbsent`). `GET /v1/workloads/:id` still returns the spec while Deleting.

### Allocation-id scope for every reader

One accessor in `overdrive-core` returns a workload's in-scope `alloc_status` rows: it takes the id's head and filters through `head.incarnation.alloc_floor.owns`. Every site that selects rows by workload id uses it: WL and `ServiceLifecycle` hydration, the `alloc_status` handler and its `restart_budget_from_rows`, `tunnel_workload`, `tunnel/select.rs`, `streaming.rs` (deploy streams must not replay an old incarnation's terminal rows), `svid_lifecycle` and `vm_reclamation` (terminal-only after completion; they gain the accessor with the rest so no raw workload filter remains). A reader that filters `alloc_status_rows()` by `workload_id` directly is a review rejection. `mint_alloc_id` numbering is `max(floor, in-scope row index + 1, issued-ledger index + 1)`, so a minted id is never below the floor.

## `[REF]` Lifecycle Gate Ownership

| Signal or state | Owning component | Promise it makes | Inputs that may gate it | States it must not gate |
|---|---|---|---|---|
| head phase `Deleting` | delete handler (one guarded txn) | the id is withdrawn from placement and held against redeploy | the delete request; head `Declared` | allocation `Running`/`Ready` of this workload (it keeps running until WL stops it); any other workload |
| allocation ended (`Terminated` rows only) | `WorkloadLifecycle` + worker | no VMM or launch of this incarnation remains | stop/supersession, boot reclamation | volume `presence`, address state |
| head phase `Deleted` | `WorkloadLifecycle` via `CompleteWorkloadDeletion` | nothing the workload owned remains held | every stage satisfied | `job stop` / `restart` of a Declared workload; observation rows (never deleted) |
| volume absent | `VolumeBacking::reclaim` executor | extents were zeroed before release | the kernel claim, no live row | the workload's `Running` state |

- **G-1 `DeleteAdmission`.** Existing evidence: ADR-0073 handler pattern, `handlers.rs:897,984` → `IntentStore::txn`. Owner: delete handler. Promise: head moves `Declared → Deleting` atomically with the `DeletionRequested` revision. Affected state: the head only. Failure projection: head not Declared → `AlreadyDeleting`/`AlreadyDeleted`/404; `Conflict` → re-decide, then 409 `conflict`; volume declared without the flag → 409 `volume_requires_flag` and nothing written. Explicitly unaffected: `Running` allocations, VIPs, other workloads. Ordering: before any teardown; consumes no timeout. Counterexample: a stop that read `Declared` and commits after the delete would write `/stop` on a withdrawn id; the head `Require` conflicts it. Evidence: acceptance on `LocalIntentStore` (concurrent transitions), Tier-1 sim invariant, production-composition test through `run_server`.
- **G-2 `RedeployRefusal`.** Owner: submit/stop/restart handlers. Promise: no Declared revision is appended while the head is `Deleting`. Failure projection: 409 `workload_deleting`, no write. Counterexample: a redeploy during the volume erase would attach a half-zeroed volume. Evidence: acceptance + the Quint invariant `I_REDEPLOY_REFUSED`.
- **G-3 `ReclaimStart`.** Owner: WL Deleting branch (the one place that emits `ReclaimWorkloadVolume`). Promise: no `Pending`/`Running`/`Draining` in-scope row exists and, by lane exclusivity (ADR-0334), no launch of this workload is in flight when the tick hydrated. Affected state: the volume only. Failure projection: `Held` or `PoolCommand` → retry with pacing; stage stays `ErasingVolume`. Unaffected: address release, allocation ending. Ordering: after `EndingAllocations`; the erase has no wall bound. Counterexample: an erase planned while a launch has passed `claim_state` and not yet spawned the VMM. Evidence: Quint (`I_NO_LEAK`, `I_ZERO_ONLY_WITHOUT_LIVE_ALLOC`), Tier-1 seeded sim (crash at each stage), Tier-3 native metal (K5 read-back).
- **G-4 `AddressRelease`.** Owner: WL Deleting branch. Promise: dataplane purge landed (programmed fingerprint `None`, backend row empty) before the addresses are released. Failure projection: allocator write failure → typed error, stage stays, retried; VIP free is read from the allocator. Unaffected: another workload's VIP (the digest includes the workload id). Counterexample: releasing the VIP first leaves `ServiceMapHydrator` unable to derive the service id for the purge. Evidence: Tier-1 allocator-port fault injection (#211 AC), Quint `I_COMPLETE_LAST`.
- **G-5 `Completion`.** Owner: `CompleteWorkloadDeletion` executor under a head `Require`. Promise: every applicable stage is satisfied now. Failure projection: `Conflict` or no-op if the head moved. Unaffected: observation rows. Counterexample: completing while the volume erase is pending would free the id for a redeploy that attaches stale data (E1). Late success cannot resurrect: the executor's head check makes a repeated or late action a no-op on a `Deleted` head. Evidence: Quint, sim invariant K4 (never reads deleted while anything is held).
- Disconnect/reconnect and restart: every stage is re-decided from observed state each tick; boot reclamation precedes the first tick; a node with no mTLS has an empty frontend allocator, so the `F` stage is vacuous; the volume stage applies only when `--volumes` was given and the spec declares a volume; on a node with no volume pool it then stays unsatisfied (`PoolUnavailable`), never vacuously complete.

## `[REF]` Formal protocol model

Subsystem `specs/quint/workload-deletion/` (spec `workload_deletion.qnt`, `hazard/deletion_hazards.qnt`, `checks.toml`, `README.md`, recorded `evidence/`; findings in `design/quint-workload-deletion-findings-1.md`). **Result (metal host, kernel 7.0.0-44): 17 of 17 checks match their expectation; `verify-evidence` passes.** Safety is TLC-exhaustive on four spec kinds (job, job+volume, service, service+volume; 471,077 distinct states, depth 65); `L_DELETE_COMPLETES` holds; the six hazards (DD-1, DD-2, DD-4, DD-5, DD-6, DD-7) each produce their counterexample; the nine named runs hold (all `ci = true`). Not modelled: the no-pool `PoolUnavailable` case (covered by a planner property test and the Tier-1 production-composition test). No counterexample to any decision. The model surfaced three design gaps (boot rebuild of facts and `F`, the acquirer of the addresses, a crash dropping the reclaimer's claim) and three clarifications; each is pinned below ("Pins the model required"). Decisions modeled: DD-1, DD-2, DD-4, DD-5, DD-6, DD-7. Abstraction: one node, one workload id, `NA` allocation indices, one volume; owners: operator (submit, stop, restart, delete), WL (hydrate, launch lane with `Pending → Running`, stop), the volume pool (presence, claim holder, dirty/zero), the allocators, the intent head. Environment actions: control-plane crash with a stray VMM, boot reclamation before any tick, a killed `lvremove` leaving a present-inactive volume, a failing allocator write. Fairness only on Overdrive's own actions (ticks, boot, executors). Named critical scenarios (one named run each): `delete_volume_less_job`, `delete_service_with_volume`, `delete_during_launch_supersedes`, `crash_at_each_stage_resumes`, `redeploy_refused_then_fresh`, `release_failure_retried_until_free`, `stop_racing_delete_conflicts`, `present_inactive_volume_reclaimed`, `volume_held_by_draining_vmm_waits`. Invariants: `I_COMPLETE_LAST`, `I_NO_LEAK` (an extent is released only after a zero pass under the claim with no later write), `I_ZERO_ONLY_WITHOUT_LIVE_ALLOC`, `I_REDEPLOY_REFUSED`, `I_FRESH_INCARNATION`, `I_NO_STRAY_STOP`, `I_ADDRESSES_FREE_AT_COMPLETE`; liveness `L_DELETE_COMPLETES`. One hazard variant per decision (DD-1 declaration removed at the delete commit, DD-2 unguarded transitions, DD-4 no floor, DD-5 completion not last, DD-6 act-once release latch, DD-7 reclaim without the claim and live-allocation gate).

Pinned conformance projection (testing.md § Quint conformance): the production owner is `WorkloadLifecycle` composed through `run_server` handlers and `ReconcilerRuntime` (as `quint_node_volume.rs`), actions map to driving ports (submit/delete/stop/restart handlers; `SimVolumeBacking` environment hooks; boot via `boot_serve`). Accessors per modeled variable: head and phase — `IntentStore::get(IntentKey::for_workload_head)`; allocation rows — `ObservationStore::alloc_status_rows()`; volume presence — `VolumeFacts::presence`; claim held — `VolumeBacking::claim_state` with `SimVolumeBacking` named arbiter (paired Tier-3 S-VOL-T3-04, existing); VIP held — `ServiceVipView::assigned_vip`; `F` held — `FrontendAddrView::frontend_of`; facts present — `ListenerFacts::fact_for`; dataplane programmed — `ProgrammedServiceView::programmed_fingerprint`. Model-only ghost variables (not projected): the volume's dirty/zero bit (its observable counterpart is the Tier-3 read-back), the stray-VMM flag.

### Pins the model required

- **Boot rebuild.** `ListenerFactStore::rebuild_from_intent` and `rebuild_frontend_addrs_from_intent` scan `workloads/*` bodies; the body persists through Deleting (ADR-0381), so both rebuild a Deleting Service unchanged (facts only while the VIP is still held, as today; `F` for every Service body). Obligation: a seeded-sim test that restarts `serve` between the delete commit and the purge and between the purge and the releases (assumption A7).
- **Acquirers.** The only acquirer of the VIP, `F` and listener facts is `submit_workload`. Pinned order: read head and body, **decide** (refuse on Deleting, `Unchanged` on identical bytes, conflict on different bytes, create otherwise) **before any allocation**; allocate only on a create path; commit the guarded create transaction; on `Conflict` release what this call newly acquired (today's VIP rollback, extended to `F`). `WorkloadLifecycle`, `ServiceLifecycle` and the hydrator only read `assigned_vip` (it returns `None` rather than allocating). So no acquisition can follow a release.
- **Claim on crash.** A reclaimer's exclusive claim is an fd; process exit closes it (`kernel/exit.c:971 @ v7.0`, `exit_files`), so a crash never leaves the claim held by Overdrive (assumption A8).
- **Completion re-checks only the head.** Correct because nothing re-acquires while Deleting and each stage is re-decided each tick before `CompleteWorkloadDeletion` is emitted; the executor's head check makes a stale or repeated action a no-op.
- **Overlapping reclaim calls.** The kernel claim is the guard: a second `reclaim` while one runs gets `Held` with no zeroing and no removal; the lane already awaits one dispatch before the next hydration.
- **Stage applicability.** `ErasingVolume` applies iff `request.volumes` and the declared spec declares a volume; it emits `ReclaimWorkloadVolume` while `presence == Present` and is satisfied when `Absent` or not applicable.

## `[REF]` Assumptions and validation items

Contract-shaping items: **none open** (none has a falsification that changes a contract; see classification). Spikes run by this DESIGN: none new — the kernel facts are read in source (above), and the pool facts the design uses (`lvremove` on present-active and present-inactive volumes, the `O_EXCL` claim, a killed removal) are proven facts of the volume feature's spike V-1 (`docs/feature/node-local-persistent-volume/spike/findings.md`).

| ID | Assumption or item | Class | Discharged by |
|---|---|---|---|
| A1 | A second exclusive open of the dm node gets `EBUSY` while the first fd is open | proven fact | `block/fops.c:656-659,682-683`, `bdev.c:558-568,608-610 @ v7.0`; spike B2b |
| A2 | `lvremove` is refused while any opener holds the device; a probe may hold it briefly | fact, bound only | `dm.c:371-372`, `dm-ioctl.c:998-1010 @ v7.0`; handled by planner pacing; Tier-3 `reclaim` test |
| A3 | `BLKZEROOUT` success means the range reads zero (fallback to zero-page writes) | proven fact | `ioctl.c:224-251`, `blk-lib.c:285-324 @ v7.0`; Tier-3 read-back (K5) |
| A4 | Boot reclamation (ends `Pending` rows, kills stray VMMs) completes before the first convergence tick | production fact | `lib.rs` boot order (reclaim steps precede the loop); the Quint model assumes it; existing boot-order coverage (no new test) |
| A5 | One lane per target serialises WL's launch dispatch and its next hydration | production fact | ADR-0334/0102, `reconciler_runtime.rs:175-196,1585` |
| A6 | `redb` write transactions are serial, so `Require` + writes are atomic | production fact | `redb_backend.rs` (single writer; precedent `IncrementU64`) |
| A7 | Boot rebuilds listener facts and `F` for a Deleting Service from the body | production fact, modeled (M3) | `listener_facts.rs:253`, `boot_rebuild.rs:122-154`; Tier-1 restart-mid-delete sim test |
| A8 | A crash closes the reclaimer's fd and so drops its claim | proven fact (M1) | `kernel/exit.c:971 @ v7.0`; Tier-3 `reclaim` killed mid-zero |
| A9 | A dead VMM's in-flight I/O drains in finite time | existing evidence, no Overdrive deadline (M2) | spike B2b; a stall shows as stage `ErasingVolume` |
| V-WD-1 | Throughput of `BLKZEROOUT` over the real pool partition for a 40 GiB volume | **non-contract-shaping**: no contract or bound the design uses changes (a longer Deleting). Not run; skipped by user ruling 2026-12-06 | closed (skipped) |

`lvremove -f` after the claim is released succeeds under the pinned lvm config (no udev) is exercised by the Tier-3 `reclaim` test itself, not a separate item.

Validation budget (design.md): the Quint subsystem is 17 checks, all `ci = true`, about 4 minutes serial (safety 92 s, heap per `checks.toml`); growth beyond it needs the user's approval. No new lane, xtask command or test tier is added.

## `[REF]` Quality attributes and enforcement

Reliability (restart-safe at every stage; nothing persists "done"), data confidentiality (zero-before-release), auditability (revisions), maintainability (one owner, one planner, no new crate), testability (pure planner, ports, Sim adapters). Enforcement: the existing dst-lint over `overdrive-reconcilers/src/**` keeps `reconcile`/`plan_teardown` pure; the `intent_key_canonical` test keeps the head and revision prefixes in one file; `IntentKey::is_lineage_key` is the only sibling-set classifier (rust.md § key prefix SSOT), covered by the existing "no hand-enumerated sibling list" review rule; the concurrent-transition acceptance test on `LocalIntentStore` is the guard for `Require`. External integrations: none new (no contract-test annotation needed).

## `[REF]` Scope limitations (each tracked by an issue)

| Item | Where pinned | Issue | To lift |
|---|---|---|---|
| History retention fixed at 12 rows per id; heads of ever-deleted ids are never evicted | DD-1 | #180 (retention knob; already tracked) | #180 adds the knob and a tombstone policy |
| The revision lineage, `current` pointer and spec generation built here | DD-1, DD-3 | #397 (items 1 to 3, split from #180) | built by this feature |
| A workload with a volume cannot be deleted without `--volumes`; volumes are not listable | DD-7 | #396 | #396 |
| Deletion actor is `Unattributed`; any endpoint client can delete | DD-8 | #81, #269 | #81 adds the attributed variant |
| `F` release is node-local | DD-6 | #388 | #388 |
| Observation rows and Views of deleted workloads are not reclaimed | DD-4 | #320, #337 | #320 |
| `overdrive job list` is unwired; the US-WD-1 "no longer listed" AC is struck | DD-9 | none (not a limitation of this feature; no list verb is added) | a list verb would be a separate feature |
| One volume per workload erased | DD-7 | #364 | #364 |
| A stuck delete (hung block device, undrained claim, persistent lvm failure) cannot be cancelled or forced; it shows as stage `ErasingVolume` | DD-7, G-3 | #398 | #398 |
| A delete of a volume-declaring workload on a node with no volume pool stays Deleting (`PoolUnavailable`) | DD-7 | #398 | #398 |

## `[REF]` DESIGN hand-off to DISTILL

Driving ports: delete verb and route, `deploy`, `job stop`, `workload restart`, `workload describe`, `serve`. Acceptance obligations beyond the stories: the Quint named runs above (conformance via `quint-connect`, both trace modes); a concurrent-transition acceptance on `LocalIntentStore` for `Require`; the planner's pure property tests (idempotence: re-planning an unchanged observation yields the same actions; monotonicity: a satisfied stage never re-emits); allocator-port fault injection for the VIP; Tier-3 native-metal K5 read-back and `reclaim` on a present-inactive volume; per-test Contract Shape declarations (planner **P**; transitions **B**; `reclaim` **B** over one volume). Each of D13 (other workloads untouched) and the six boundary scenarios of design.md has its executable obligation in the stories above plus G-1..G-5; "feature disabled" is the no-pool / no-mTLS node where volume and `F` stages are vacuous.
