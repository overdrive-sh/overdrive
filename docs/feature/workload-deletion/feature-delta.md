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
| `workloads/<id>` body, `current` pointer, `revisions/<hash>` rows | `submit_workload` `put_if_absent` (`handlers.rs:~540`); revision rows and pointer are #180 items 1-3, built here | body never deleted | **changes** (S01): delete appends a deletion revision and points `current` at it; history kept under a fixed retention bound (D10) |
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

6 stories, 5 bounded contexts touched (operator CLI/HTTP, intent store and workload lifecycle, service dataplane and allocators, volume backing, observation store), effort roughly 11 to 13 days across six slices. Oversized signals met: 1 (more than 3 contexts), because the work is cross-cutting by construction; the story count and the walking-skeleton integration points (CLI, route, intent store, reconciler) are under the thresholds. The volume object was already split out into its own feature (#396, R2); splitting the rest by outcome would break D2 (full deletion), so it stays one feature cut into six production-drivable slices. Slice 01 grew (revision history substrate, #180 items 1-3, is its carrier) to about 3 days, the top of the bound; slice 03 (volume erase) carries a Quint obligation. DESIGN may split either, which this wave would accept.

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

**Technical notes:** builds #180 items 1-3 (revision rows, `current` pointer, spec `generation`); the GC branch today stops Running rows only. After the history retention bound a deleted id may read as unknown. **Dependencies:** none unmet. **KPIs:** K1, K4.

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

## `[REF]` Scope limitations (proposals; no issue created)

Each limitation names where it is pinned and the existing issue that tracks it. Existing numbers are cited from the issue files in `.context/`; confirm each with `gh issue view <N> --comments` at DESIGN (this run had no shell).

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

No new issue is proposed: each limitation above already has one (#396, #180, #265 named by the rulings; confirm each with `gh issue view <N> --comments` at DESIGN). Proposed housekeeping, for the user: a comment on #211 recording the source corrections table (its text predates `/v1/workloads`, R-76 and ADR-0322), and a check of the "ADR-0220" citations in #320 and #337.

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
