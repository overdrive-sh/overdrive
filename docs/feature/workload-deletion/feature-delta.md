# Feature-Delta — workload-deletion (DISCUSS)

> Status: DISCUSS authored 2026-12-06 by Luna (nw-product-owner), revised the same day to the user's rulings R1-R5 (all decided, below), and revised again on 2026-12-07 after the final review gate (rulings 2, 3 and 4 and the DISCUSS findings; see "Changed assumptions"). Lean density, Tier-1 `[REF]` sections. Slice briefs under `slices/`. DISCUSS owns WHAT; mechanism (reconciler shape, revision/incarnation encoding, erase strategy) stays open for DESIGN. No GitHub issue was created and no deferral is recorded without an existing issue number.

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
| D6 | Volume erase (only under `--volumes`) obeys the entry contract: **E1** complete the delete (leave Deleting) only after the node reports the volume removed, and refuse a same-id redeploy meanwhile; **E2** take the exclusive claim, zero the whole device, release the claim, then remove it, and treat a present-but-inactive volume as ordinary (no persistent `reclaiming` marker: approved deviation from #211's E2, DD-7); **E3** plan erase only when the workload has no `Pending` or `Running` allocation. | #211 comment 5; volume feature-delta § Entry contract |
| D7 | **Deleting is an observable state.** From acceptance until completion the workload is reported as Deleting; it is never reported as gone while an allocation, a volume being erased or an address it owns is still held. After completion describe reports it as Deleted, not 404. | Requirement from E1 and the Ana arc; R4 |
| D8 | **A same-id deploy is refused while the id is Deleting**, naming the state (and, when it applies, that the volume is still being erased). After completion the id deploys as a first deploy. | E1; R4 |
| D9 | **Idempotent and total over states**: delete accepts a Running, stopped, Pending or crash-looping workload; a repeat delete during Deleting is accepted and reports the same in-progress state; a repeat after completion reports Deleted and exits zero; a never-declared id is refused with a named error and changes nothing. | UX depth (Comprehensive) |
| D10 | **Delete appends a deletion revision; it does not erase the spec history.** Live per-workload keys other than revisions (`workloads/<id>/stop`, `/kind`, and any other sibling) are removed **at completion** (they stay during Deleting so the id is held and every reader keeps working), decided structurally by the key type, never from a hand-listed set. Revision rows (`workloads/<id>/revisions/<hash>`) and the `current` pointer persist under a fixed retention bound; the operator-tunable knob is #180's. | R4; `rust.md` § "A key prefix and its record classifier are ONE SSOT" |
| D14 | **A volume is erased only on request.** `workload delete <id> --volumes` erases the volumes the deleted workload used (like `docker compose down -v`), never another workload's unattached volumes; a host-wide sweep is `volume prune` in #396. Without `--volumes`, a workload that has a volume is refused (error names `--volumes`); #396 lifts the refusal. A workload with no volume: `--volumes` is a no-op. Nothing erases a volume automatically. | R2 = D; #396 |
| D15 | **Incarnation.** A same-id redeploy inherits nothing: it never reads an earlier incarnation's observation rows or reconciler Views. Delete never deletes observation rows (space reclaim stays with #320). | R4 |
| D16 | **Deletion audit.** A bounded deletion record, separate from state rows, designed together with #265; actor `unattributed` until #81. | R4 |
| D11 | **Convergent and restart-safe**: a `serve` restart at any point of a delete finishes it without operator action (observe, diff, converge; `reconcilers.md` Bar 1 at minimum). | `reconcilers.md`; appliance OS has no operator shell |
| D12 | **Driven only through production entry points**: real `overdrive serve`, real `overdrive deploy`, the new delete verb. No test-installed rule, map entry, listener, row or address. A `Sim*` adapter at a port boundary is allowed. | CLAUDE.md § vertical slices |
| D13 | Deleting one workload touches nothing owned by another workload. | Requirement |

## `[REF]` Premise grounding (every state produced by `serve` + `deploy`)

| State the feature must handle | Production producer |
|---|---|
| Running, stopped, Pending and crash-looping workloads | `POST /v1/workloads` (`handlers.rs:303`), `stop_workload` (`:897`), `WorkloadLifecycle` convergence |
| A Service with VIP, `F`, listener facts, `service_backends` rows, SERVICE_MAP entries | submit step 4a `frontend_addr_allocator.assign` (`handlers.rs:448`), step 4b `allocator.allocate(digest)`, `listener_facts.upsert` (`handlers.rs:~555`); `ServiceLifecycle` writes the row, `ServiceMapHydrator` programs the map |
| A volume | `[vm.volume]` in a deployed VM workload; `VmDriver::attach_volume` → `VolumeBacking::ensure` (`vm_driver.rs:1397-1445`) when the node composes a volume pool (`AppState.volume_backing` is `Some`) |
| A workload whose intent is withdrawn while allocations or rows remain | **Not produced today.** Nothing deletes a `workloads/*` key except `workload restart` clearing `/stop` (`handlers.rs:1019-1025`). This is the gap the feature closes; the GC branch (`workload_lifecycle.rs:~797-830`) is currently unreachable in production. |
| An LV with no declared workload | Produced by a data-directory wipe (volume feature-delta § Exposures, ADR-0313). Not this feature's input: nothing erases it automatically (R5); the volume object and `volume prune` are #396. |

## `[REF]` Inventory: what a delete must account for

Verdict: **removes** (the delete must), **already** (the existing alloc-stop path does it once allocations end), **leaves** (and why), **open** (DESIGN question or user decision). Citations from the code sweeps; `~` marks approximate lines.

| Artifact | Created / read at | Today on intent withdrawal | Verdict |
|---|---|---|---|
| `workloads/<id>` body, `current` pointer, `revisions/<hash>` rows | `submit_workload` `put_if_absent` (`handlers.rs:~540`); revision rows and pointer are #397 (split from #180 items 1–3), built here | body never deleted | **changes** (S01a creates the head and revision rows on deploy; S01b: delete appends a deletion revision and points `current` at it); history kept under a fixed retention bound (D10) |
| `workloads/<id>/stop` | `stop_workload` (`aggregate/mod.rs:1770`) | cleared only by `restart` (`handlers.rs:1024`); a stale one would pre-stop a fresh deploy | **removes at completion** (S01b, S02) |
| `workloads/<id>/kind` | submit (`handlers.rs:508`; key `:1811`) | never deleted; an absent kind defaults to Service (`workload_lifecycle.rs:~573`) | **removes at completion** (S01b) |
| `workloads/<id>/generation` (restart) | `restart` `IncrementU64` (`:1789`) | never deleted; monotone by design | **resolved** (OQ5, DD-3): two counters stay two; removed at completion |
| any other non-revision key under the prefix | `IntentKey::workload_prefix` / `is_canonical_workload_record` (`:1740/1757`) | invisible to scans by design | **removes** structurally, at completion (D10) |
| Deletion audit record | new (D16) | none | **adds** (S01b), bounded, with #265; actor `unattributed` |
| Running allocations, VMM, cgroup scope, run dir, rootfs clone, guest lease, CID, probe tasks, listener board | `StopAllocation` path (`action_shim/mod.rs:3191-3345`, `vm_driver.rs:1786`, `guest_network.rs:1107`) | GC branch stops **Running** rows only | **already** for Running; **Pending/Draining skipped** → S06 || mTLS legs per allocation | `MtlsInterceptWorker::stop_alloc` (`mtls_intercept_worker.rs:2775`) | on alloc stop | **already** |
| SVID held in `IdentityMgr` | `DropSvid` when `¬running ∧ held` (`svid_lifecycle.rs:544-550`) | removed after the allocation ends | **already** |
| `issued_certificates` audit rows | append-only observation rows | no delete path | **leaves**: an audit trail, a property of the mechanism, not a limitation |
| Service VIP (allocator entry `alloc/v\x01<digest>`) | `persistent_service_vip.rs:58`, release `:291` | `service_vip_release_emission` (`workload_lifecycle.rs:1316`) needs `service_spec_digest` (`:505`, `:1323`); no delete path ever reaches it; act-once View marker (`:275`, `:2171`). (Under DD-1 the body stays through Deleting, so the digest stays readable; see Changed assumptions.) | **removes** (S05) |
| Frontend `F` (in-memory, keyed by `MeshServiceName`) | `assign` (`handlers.rs:448`); rebuilt at boot from intent scan; `release` (`frontend_addr_allocator.rs:233`) | no production caller | **removes** (S05); cluster-consistency is #388 |
| Listener facts (in-memory) | `upsert` at submit; `remove_workload` (`listener_facts.rs:196`) | no production caller; evicting before the purge lands strands the slot (`project_service_desired` returns `Err`) | **removes**, after the purge (S04); ordered by DD-6 |
| `service_backends` row | written by `ServiceLifecycle` | no delete in the `ObservationStore` trait; nothing withdraws the row, so the stale healthy row stands (`service_lifecycle.rs:~1003, ~1113`) | **removes or inerts** (S04); resolved by DD-1/DD-5 (the dataplane purge completes before the delete does) |
| SERVICE_MAP / Maglev / REVERSE_NAT entries | `ServiceMapHydrator` (`service_map_hydrator.rs`) | purge on stop works because facts and row exist; after withdrawal the stale row reads as "already programmed" | **removes** (S04) |
| NameIndex / `ServiceBackendsResolve` / `BackendIndex` (DNS name `<id>.svc.overdrive.local`) | folded from `service_backends` rows and the allocator snapshot | stays stale until the row changes | **removes** as a consequence (S04) |
| Public L7 Route naming the workload | `public-ingress/route-set` singleton, `Route.service_listener.service: WorkloadId` (`public_ingress.rs:373-380`, `route_set.rs`) | untouched; gateway answers `ServiceAbsent` (`gateway/frontend.rs:40-68`) | **leaves** (R3): left declared, named in the delete output (S04) |
| Raw-TCP public exposure | the `listeners` list inside the Service intent; no separate store | vanishes with the intent and the listener facts | **removes** as a consequence (S04); withdrawing one exposure alone is #380 |
| Node-local volume (LV `ovd-<first 32 hex of sha256(WorkloadId)>` in VG `overdrive`) | `VolumeBacking::ensure` / `claim_state` only (`volume_backing.rs:92,119`; host impl `:152,234,295,322`) | no remove, list, zero or `reclaiming` marker exists; no volume status row | **removes only under `--volumes`** (S03, D14); without the flag the delete is refused; shape resolved by DD-7 |
| `alloc_status`, `probe_result`, lifecycle-occurrence rows of the workload | no delete or retire method on `ObservationStore` (`observation_store.rs:1508`) | persist | **leaves** (D15): scoped by incarnation so the next incarnation never reads them; space reclaim is #320's |
| Reconciler Views keyed by the workload | `WorkloadLifecycleView` (`restart_counts`, `last_failure_seen_at`, `issued_generation`, `released_for_deletion`, reclaim maps; `:2128-2190`), `ServiceLifecycleView`, hydrator `retries` | `ViewStore::delete` (`view_store/mod.rs:219`) has no production caller; the runtime never prunes a vanished target | **inert by incarnation scoping** (S02, D15); resolved by DD-4 |
| `node_health`, `workflow/all`, `node/<id>` targets, gateway SVID | per node or global | not workload-scoped | **leaves** (nothing to do) |

## `[REF]` Scope assessment: PASS with a flag

7 stories (US-WD-1 split into 1a and 1b, ruling 4, 2026-12-07), 5 bounded contexts touched (operator CLI/HTTP, intent store and workload lifecycle, service dataplane and allocators, volume backing, observation store), effort roughly 11 to 13 days across seven slices. Oversized signals met: 1 (more than 3 contexts), because the work is cross-cutting by construction; the story count and the walking-skeleton integration points (CLI, route, intent store, reconciler) are under the thresholds. The volume object was already split out into its own feature (#396, R2); splitting the rest by outcome would break D2 (full deletion), so it stays one feature cut into seven production-drivable slices. Slice 01 grew (revision history substrate, #397 (split from #180 items 1–3), is its carrier) to about 3 days; the user ruled it split into 01a (head, revisions and guarded transitions, visible through describe and the existing submit/stop refusals) and 01b (the delete verb, its stream and describe-after-delete), about 1.5 days each. Slice 03 (volume erase) carries a Quint obligation; DESIGN may split it, which this wave would accept.

## `[REF]` Decisions (user rulings, 2026-12-06: all decided)

- **R1, verb.** `overdrive workload delete <id>`, route `DELETE /v1/workloads/:id`. Waits and streams progress by default; `--detach` returns once the delete is accepted.
- **R2 = D, volumes** (evidence: `docs/research/orchestration/workload-deletion-volume-lifecycle-comprehensive-research.md`). A volume becomes a first-class object in a separate feature, **#396**. Here: `workload delete <id> --volumes` erases the volumes the deleted workload used (exclusive claim, zero, release, remove; #211 E2/E3; no persistent `reclaiming` marker: **approved deviation from #211's E2, DD-7, user ruling 2026-12-06**), like `docker compose down -v`, and never touches another workload's unattached volumes (a host-wide sweep is `volume prune` in #396). `workload delete <id>` without `--volumes` on a workload that has a volume is refused, the error says to pass `--volumes`, because otherwise the volume would be left detached and invisible; #396 lifts the refusal. A workload without a volume: `--volumes` is a no-op. The old `--yes` acknowledgement and the automatic orphan-volume reconciler are dropped.
- **R3, Routes.** Left untouched and named in the delete output.
- **R4, state history** (evidence: `docs/research/architecture/state-history-deletion-audit-comprehensive-research.md`).
  - **Intent:** delete appends a deletion revision. The workload is `Deleting` and holds its id (a same-id redeploy is refused) until teardown completes; spec history is kept under a fixed retention bound, the tunable knob is #180's.
  - **#180 subset built here:** items 1-3 (revision rows `workloads/<id>/revisions/<hash>`, a `current` pointer, a spec `generation`). DESIGN reconciles that generation with the restart `/generation` key.
  - **Incarnation:** a same-id redeploy inherits nothing: an earlier incarnation's observation rows and reconciler Views never reach it. Delete never deletes observation rows; reclaiming their space stays with #320.
  - **Audit:** a bounded deletion record separate from state rows, designed with #265; actor `unattributed` until #81.
  - **After the delete:** `describe` reports the workload as deleted rather than 404 (minimal; the deletion revision makes it possible).
- **R5, orphan volumes.** Resolved by R2: nothing erases a volume automatically.

## `[REF]` User stories

All trace to **J-OPS-008**. Persona Ana Moreno. Working verb `overdrive workload delete <id>` (R1). No story is `@infrastructure`: every slice carries a value story.

US-WD-1 was split by user ruling 4 (2026-12-07) into **US-WD-1a** (the lifecycle record and its guarded transitions, visible through describe and the existing submit/stop refusals) and **US-WD-1b** (the delete verb, its stream and describe-after-delete). Each is drivable through the production entry points. Other stories that name "US-WD-1" depend on both.

### US-WD-1a: A workload's lifecycle is recorded and changes safely

**Job:** J-OPS-008

**Elevator Pitch:**
- **Before:** Ana's `nightly-report` has no recorded lifecycle: `overdrive workload describe nightly-report` says nothing about it, and two overlapping `deploy`, `stop` and `restart` calls are not guarded against each other.
- **After:** Ana runs `overdrive deploy nightly-report.toml` and `overdrive workload describe nightly-report`; she sees the lifecycle `declared`. Two `overdrive job stop nightly-report` calls at once report it stopped once and already stopped the other time; redeploying the same file says unchanged and a different spec is refused as today.
- **Decision enabled:** Ana decides the lifecycle describe shows can be trusted before any destructive verb exists.

**Problem:** Ana Moreno's lifecycle verbs each write their own keys with no record of the workload's lifecycle and no guard against a concurrent verb. A delete has nothing to carry its Deleting state on, and an overlapping stop or restart could leave a stray marker.

**Who:** Operator on a single-node dev host.

**Solution (behavior):** deploy records the workload's lifecycle (a head naming the current revision, with revision history under a fixed bound, DD-1); every lifecycle change (deploy, stop, restart) is one guarded transaction against that head (DD-2); describe reports `declared`. No delete verb in this story.

**Domain examples:**
1. First deploy: Ana deploys `nightly-report`; describe shows lifecycle `declared`.
2. Same bytes, other bytes: she redeploys the identical file (unchanged) and then a different spec for the same id (refused as today).
3. Overlap: two `job stop nightly-report` calls arrive together; one stops it, the other reports already stopped; no stray marker.

**UAT scenarios:**
```gherkin
Scenario: A deployed workload is described as declared
  Given Ana deploys "nightly-report"
  When Ana describes "nightly-report"
  Then describe reports its lifecycle as declared
  And a never-declared id still answers not found

Scenario: Redeploying is unchanged for the same spec and refused for another
  Given "nightly-report" is declared
  When Ana deploys the identical spec
  Then the deploy reports unchanged
  And deploying a different spec for the same id is refused as it is today

Scenario: Two simultaneous stops report one stop
  Given "nightly-report" is Running
  When two "overdrive job stop nightly-report" calls arrive together
  Then exactly one reports it stopped and the other reports it already stopped
```

**Acceptance criteria:**
- [ ] A deploy records the lifecycle; describe reports `declared` (200); a never-declared id still answers 404.
- [ ] Identical redeploy is unchanged; a different spec for a declared id is refused with today's conflict; existing stop, restart and describe behavior is unchanged.
- [ ] Two overlapping lifecycle calls on one id never both commit; exactly one commits and the other re-reads and decides again (DD-2).
- [ ] Revision history is bounded by the fixed retention bound; the operator knob is #180's.
- [ ] Driven through real `serve` + `deploy` + `stop`/`restart` + `describe`, no test-installed state (D12).

**Technical notes:** builds #397 (split from #180 items 1–3): revision rows, `current` head, spec `generation`; DD-1, DD-2, ADR-0381, ADR-0382. Create becomes one guarded transaction, which also closes today's partial-create window. **Dependencies:** none unmet. **KPIs:** K3 (substrate), K4.

### US-WD-1b: Delete a volume-less Job and watch it go

**Job:** J-OPS-008

**Elevator Pitch:**
- **Before:** Ana's finished Job `nightly-report` can only be stopped; its declaration stays forever.
- **After:** Ana runs `overdrive workload delete nightly-report` and `overdrive workload describe nightly-report`; the verb streams progress until done, and describe then says `nightly-report was deleted`.
- **Decision enabled:** Ana decides the workload is really gone and reclaims the id, without wiping the data directory.

**Problem:** Ana Moreno deployed `nightly-report` (a VM Job) and `web` (a Service). She is done with `nightly-report`. Stop keeps the declaration; the only cleanup is deleting the data directory, which would also destroy `web`.

**Who:** Operator on a single-node dev host; irreversible actions make her careful.

**Solution (behavior):** `overdrive workload delete <id>` (waits and streams by default, `--detach` returns once accepted) appends a deletion revision, drives allocations to an end, keeps the workload Deleting until done, then reports it Deleted (D7, D9, D10, D16). This story's inputs are volume-less workloads; the volume refusal and `--volumes` arrive in US-WD-3, before the feature ships. Builds on US-WD-1a.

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

Scenario: A stopped workload can be deleted
  Given "nightly-report" was stopped with "overdrive job stop"
  When Ana deletes "nightly-report"
  Then describe reports it deleted and, once the delete completed, no live key other than revision history remains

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
- [ ] The delete appends a deletion revision and repoints `current`; the non-revision live keys stay during Deleting and are gone **at completion**, decided from the prefix (D10); spec history persists under the fixed bound.
- [ ] A bounded deletion audit record exists, separate from state rows, with actor `unattributed` (D16).
- [ ] Never-declared id: non-zero exit, named error, nothing changed. Repeat during Deleting: exit zero, same state (D9).
- [ ] Another workload's allocations, VIP, mesh name and volume are unchanged (D13).
- [ ] Driven through real `serve` + `deploy` + the verb, no test-installed state (D12).

**Technical notes:** uses the head and revision rows built in US-WD-1a; the GC branch today stops Running rows only. A deleted id keeps its head as a tombstone and reads as deleted indefinitely (DD-1); the audit record has no operator read surface until #265 (see limitations). **Dependencies:** US-WD-1a. **KPIs:** K1, K4.

### US-WD-2: Reuse the id after a delete as a first deploy

**Job:** J-OPS-008

**Elevator Pitch:**
- **Before:** Even after a delete, Ana would not trust redeploying `nightly-report`: it might inherit the old restart budget, crash history, a sticky stop marker or old allocations.
- **After:** Ana runs `overdrive deploy nightly-report.toml` after the delete completes and `overdrive workload describe nightly-report`; she sees one fresh allocation Running, restart count 0 and none of the old allocations. During Deleting the same deploy is refused with `nightly-report is Deleting`.
- **Decision enabled:** Ana decides the name is hers to reuse and that a deploy is safe to run immediately after a delete.

**Problem:** Ana's `nightly-report` had exhausted its restart budget (5 restarts, `RESTART_BACKOFF_CEILING`) before she deleted it. A redeploy that inherits that budget would fail on its first crash; one issued during Deleting could attach half-removed state.

**Solution (behavior):** a same-id deploy inherits nothing from the deleted incarnation: its observation rows and reconciler Views are never read by the new one, and no row is deleted (D15); a deploy on a Deleting id is refused (D8).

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
- [ ] A same-id redeploy inherits nothing from the deleted workload, and its spec generation does not regress below one already issued.

**Technical notes:** incarnation scoping (DD-4, ADR-0384) and generation reconciliation (DD-3, ADR-0383) are settled in DESIGN. **Dependencies:** US-WD-1a, US-WD-1b. **KPIs:** K3.

### US-WD-3: Erase a workload's volumes with `--volumes`, and never hand the data to anyone

**Job:** J-OPS-008

**Elevator Pitch:**
- **Before:** Ana's `herdr-box` volume (40 GiB) can never be freed; stopping keeps it, and the pool only shrinks.
- **After:** Ana runs `overdrive workload delete herdr-box --volumes` and `overdrive workload describe herdr-box`; she sees `Deleting` with `erasing_volume` among what remains, then `herdr-box was deleted`; a redeploy of `herdr-box` is then accepted as a first deploy. Without `--volumes` the delete is refused with an error telling her to pass it.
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
  Then describe shows Deleting with "erasing_volume" among what remains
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
  Given "herdr-box" is Deleting with its volume being erased
  When Ana deploys "herdr-box"
  Then the deploy is refused naming the Deleting state and "erasing_volume" among what remains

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
- [ ] Erase takes the exclusive claim, zeroes the whole device, releases the claim, then removes the volume (E2 as amended by DD-7: no persistent `reclaiming` marker; the failure it guarded is closed by E3, the held claim and boot reclamation); an inactive volume is an ordinary input.
- [ ] No erase is planned while the workload has a `Pending` or `Running` allocation (E3).
- [ ] The erase request (`--volumes`) survives a `serve` restart with the deletion revision; no reconciler erases any volume without a recorded delete request (R5).
- [ ] The reclaimed space is free in the pool afterwards.

**Technical notes:** today the port has `ensure` and `claim_state` only; no list, zero or remove exists (`volume_backing.rs:92,119`); DD-7 adds `presence` and `reclaim`. The LV name is derivable from the workload id, so the erase needs no volume discovery. This is a concurrent, crash-sensitive protocol (claim, erase, launch, crash): DESIGN carries a model-checked Quint specification and a pre-approval spike for erase time on a 40 GiB volume (`design.md`). **Dependencies:** US-WD-1b; volume feature (#348, delivered); #396 lifts the refusal later. **KPIs:** K2, K5.

### US-WD-4: A deleted Service stops being served

**Job:** J-OPS-008

**Elevator Pitch:**
- **Before:** A Service whose declaration is withdrawn would keep its SERVICE_MAP entries pointing at dead backends and keep answering its mesh name.
- **After:** Ana runs `overdrive workload delete dns-resolver` and then `dig @<node-dns> dns-resolver.svc.overdrive.local`; she sees `NXDOMAIN`, and the finalize capture's `bpftool map dump` shows no entry for the Service's VIP.
- **Decision enabled:** Ana decides clients can no longer reach the retired Service and its address can be reused.

**Problem:** A Service has a VIP, a frontend address `F`, listener facts, a `service_backends` row, dataplane entries and a DNS name. Nothing withdraws the healthy `service_backends` row or the dataplane entries once the workload is retired, so the stale row stands and the dataplane keeps it.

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

Scenario: New connections to a deleting Service are refused cleanly
  Given "dns-resolver" is Deleting and a public Route names it
  When a client connects through the public ingress
  Then the gateway answers that the service is absent

Scenario: Stop keeps what delete removes
  Given "dns-resolver" is stopped
  Then its listener facts, VIP and frontend address are still held
```

**Acceptance criteria:**
- [ ] After completion no `SERVICE_MAP`, Maglev or `REVERSE_NAT_MAP` entry exists for the deleted Service's VIP, asserted through the sim dataplane (Tier 1); the real-kernel evidence is the finalize EDD capture (user ruling 2, 2026-12-07: no Tier-3 `bpftool` test; the purge path is existing code and `programmed_service_view_equivalence.rs` checks the sim against the real adapter).
- [ ] The Service's mesh name answers NXDOMAIN and the in-memory name index holds no entry for it.
- [ ] Listener facts are evicted only after the dataplane purge has landed.
- [ ] `job stop` still leaves facts, VIP and `F` held (D3 guard).
- [ ] Raw-TCP exposure of the Service disappears with it (no separate state).
- [ ] The delete output names every Route that references the workload, and none is removed (R3).
- [ ] The public-ingress resolver answers "service absent" for a workload whose lifecycle is not `declared`; covered by a resolver unit test in `overdrive-gateway`, not an end-to-end test (user ruling 3, 2026-12-07).

**Technical notes:** the purge must complete before the delete does (DD-1, DD-5, DD-6). **Dependencies:** US-WD-1b. **KPIs:** K2.

### US-WD-5: The VIP and frontend address come back, even through a failed release

**Job:** J-OPS-008

**Elevator Pitch:**
- **Before:** A deleted Service's VIP and mesh frontend address stay allocated for the node's lifetime; no delete path releases them.
- **After:** Ana deletes `dns-resolver`; `overdrive workload describe dns-resolver` shows `Deleting` with `releasing_addresses` among what remains while a release has not yet succeeded, then `dns-resolver was deleted` once both addresses are free; her next deploy of a Service takes a free address.
- **Decision enabled:** Ana decides the address pools are not slowly draining and a failed release will be retried without her.

**Problem:** No delete path releases the VIP or `F`, and the existing release action is gated by an act-once marker in a View field fsynced before the release runs, so one failed allocator write is never retried.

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
- [ ] The VIP is released after a delete, however the delete was interrupted or retried; no extra digest store is added.
- [ ] An injected allocator delete failure during a real `serve` + `deploy` + delete ends with the VIP free (Tier 1 through the allocator port), per #211.
- [ ] A restart of `serve` between withdrawal and release still ends with both addresses free (`F` is rebuilt from intent at boot, so its release cannot depend on the workload still being live; DD-6).

**Technical notes:** `ServiceVipView::assigned_vip(digest)` needs a digest, read from the declared revision's intent (DD-6); one mechanism serves both VIP and `F` (#211 comment 3). Multi-node consistency of `F` is #388. **Dependencies:** US-WD-1b, US-WD-4. **KPIs:** K2.

### US-WD-6: Delete at any moment, including mid-launch and across a serve restart

**Job:** J-OPS-008

**Elevator Pitch:**
- **Before:** A delete issued while a workload is still launching or waiting for a volume claim has no defined result, and a `serve` restart halfway has no defined result either.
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

Scenario: A tunnel into a Deleting workload is refused
  Given "herdr-box" is Deleting
  When Ana opens a tunnel to "herdr-box"
  Then the tunnel is refused naming the Deleting state

Scenario: Reclaim never overlaps a live launch
  Given a delete is accepted while a launch of "herdr-box" is passing the volume claim check
  When the control plane crashes and boots again
  Then no VMM attaches the volume while its erase holds the exclusive claim, and the delete completes
```

**Acceptance criteria:**
- [ ] A workload in any lifecycle state the Sim drivers can produce (Pending behind a volume claim, Running, crash-backoff, stopped) is deletable and ends deleted. **Narrowed 2026-12-07 (review M3):** Draining and waiting-for-capacity rows cannot be produced by the Sim; their evidence is the pure planner property over observed rows (those rows emit nothing and block completion, DD-5), a unit proxy and not an end-to-end run.
- [ ] A `serve` restart at any point of the delete finishes it without the operator repeating the verb (D11); asserted by a seeded `overdrive-sim` invariant that prints the seed.
- [ ] Reclaim is not planned while a `Pending` or `Running` allocation exists (E3), including after a crash.
- [ ] `workload restart`, `deploy` and `tunnel` on a Deleting id are refused naming the state.

**Technical notes:** DESIGN's `Lifecycle Gate Ownership` section applies (the delete gates the volume erase, the completion of the deletion and the address release). **Dependencies:** US-WD-1b; interacts with US-WD-3. **KPIs:** K1, K4.

## `[REF]` Slice map (outcome-ordered; briefs in `slices/`)

| # | Slice | Outcome | Story | Learning hypothesis (disproves X if it fails) |
|---|---|---|---|---|
| 01a | `slice-01a-record-the-lifecycle.md` (~1.5 days) | A deployed workload has a recorded lifecycle that describe reports; deploy, stop and restart change it through guarded transactions | US-WD-1a | Conditional transactions on a head key make lifecycle changes safe against overlapping verbs on the existing production verbs, with no second persistence mechanism |
| 01b | `slice-01b-delete-a-volume-less-job.md` (walking skeleton, ~1.5 days) | Ana deletes a Job and watches it go; describe then reports it deleted | US-WD-1b | A deletion revision plus the head makes Deleting observable and restart-safe on the existing reconciler primitives, with completion last |
| 02 | `slice-02-reuse-the-id.md` | The id is reusable as a first deploy | US-WD-2 | Incarnation scoping makes a deleted workload's rows and Views inert without deleting rows or pulling #320 in |
| 03 | `slice-03-erase-volumes-with-flag.md` (titled "Erase a workload's volumes with `--volumes`") | `--volumes` erases the workload's volumes; without it the delete is refused | US-WD-3 | E1-E3 erase is safe against a launch race and a crash, and a 40 GiB erase fits a bounded operation |
| 04 | `slice-04-stop-serving-a-deleted-service.md` | Dataplane, DNS and backends of a deleted Service are gone | US-WD-4 | Withdrawing the intent last does not strand the purge |
| 05 | `slice-05-return-the-service-addresses.md` | VIP and `F` come back, retried from allocator state | US-WD-5 | One digest source serves both allocators and survives a restart |
| 06 | `slice-06-delete-at-any-moment.md` | Delete is safe mid-launch and across a restart | US-WD-6 | The GC branch's Pending/Draining gap and the E3 crash sequence are closed |

**Priority rationale.** 01a first: it lands the head, revision rows and guarded transitions on verbs that already exist, so every later slice rests on a lifecycle that overlapping verbs cannot corrupt, and it is demonstrable alone. 01b second: it is the walking skeleton through real `serve` and the new verb, and it proves the deletion revision and head carry a Deleting state that resumes after a restart. 02 third: cheap, and it makes the id clean for 03 to 05 (incarnation scoping). 03 fourth by learning leverage: the only irreversible-data outcome, a new port, a Quint obligation, and the slice most likely to be re-cut. Order re-checked after the rulings and again after the 2026-12-07 split: 01 became 01a then 01b, the rest unchanged; the orphan-volume reconciler is gone, so 03 is smaller than before. Slices 01a, 01b and 02 are volume-less; the feature does not ship before 03 lands the refusal, so no release can delete a volume-bearing workload unguarded. 04 then 05: independent of 03; 05 needs 04's purge order. 06 last because it hardens every earlier slice's stages; each earlier slice's acceptance already requires restart-safety for its own stage. 04 and 05 may swap with 03 if the user wants Services before volumes.

## `[REF]` Walking-skeleton strategy

Brownfield evaluation (Decision 2, "Depends"): `serve`, `deploy`, `stop`, `restart`, `describe`, the intent store and `WorkloadLifecycle` with its unreachable GC branch all exist and run in production. Missing: the verb and route, the revision history and `current` pointer with its deletion revision, and every owner-side teardown listed in the inventory. **The walking skeleton is slices 01a and 01b**: 01a records the lifecycle through the existing verbs and describe, 01b deletes a volume-less Job through real `serve` and the verb, thin and live. 01a is itself production-drivable (not a horizontal layer). Slices 02-06 each thicken one outcome on the same path. Strategy: B (real local resources, real `serve`), with `Sim*` adapters only at port boundaries; the CLI-binary evidence is an EDD capture (tests never spawn the `overdrive` binary), the in-process lanes drive `commands::workload` and `run_server`.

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
- Deleting a Schedule (not producible today: the Schedule submit arm is rejected, `handlers.rs:~340`); node deletion (not producible today: no node-deletion verb exists); operator authorization for delete (#81, #269).

## `[REF]` Outcome KPIs

Objective: an operator retires any workload with one verb and nothing it owned stays on the node.

| # | Who | Does what | By how much | Baseline | Measured by | Type |
|---|---|---|---|---|---|---|
| K1 | Ana, operator | Retires a deployed workload (Job, Service, workload with volume via `--volumes`) with the verb alone, no data-dir wipe or manual cleanup | 100% of the three shapes reach "deleted" with no further operator action, including across one `serve` restart | 0% (no path) | Tier 1 production-composition test through `run_server`; one EDD capture on native metal | Leading |
| K2 | Ana | Finds no residue of a completed delete | 0 residual items across: allocation, VMM, SERVICE_MAP/Maglev/REVERSE_NAT entries for the VIP, VIP held, `F` held, listener facts, `service_backends` healthy row, and (with `--volumes`) the volume LV | Every item survives today | Tier 1 per-item assertions at the port that owns each (sim dataplane, allocator ports, sim volume port); the finalize EDD capture is the real-kernel evidence (user ruling 2, 2026-12-07; no Tier-3 `bpftool` test) | Leading |
| K3 | Ana | Redeploys a deleted id and gets a first deploy | 100% of redeploys after completion show restart count 0, no old allocations, no inherited stop marker; 100% refused during Deleting | Not reachable | Acceptance tests; describe output | Leading |
| K4 | Ana | Sees an honest state throughout | 0 observation windows where the workload reads deleted (or its id deployable) while an allocation, volume being erased or address it owns is held | n/a | Seeded sim invariant over the delete trajectory (prints the seed) | Leading |
| K5 | Another workload | Never reads a deleted workload's data | 0 non-zero bytes across the whole of a volume created over reclaimed extents | n/a | Native-metal test reading the new volume end to end | Leading, safety |

K6 (safety): a delete never erases data the operator did not request. 0 volumes erased without `--volumes`; 0 volumes of another workload touched; 100% of volume-bearing workloads refused without `--volumes`. Measured by acceptance tests at the volume port (Leading, safety).

Guardrails (must not degrade): `job stop` and `workload restart` stay non-destructive (VIP, `F`, facts, volume held); existing stop-purge and restart tests stay green; boot time with an existing volume group is unchanged.
North star: K2. Hypothesis: we believe a Deleting lifecycle carried by a deletion revision and completed last, owner-side teardown and allocator-state-driven retry will let Ana retire a workload with one verb; we will know when K1 and K2 hold for all three shapes across a `serve` restart.

## `[REF]` Open DESIGN questions

Closed by the rulings (not DESIGN questions any more): the verb, the data-loss acknowledgment, Routes, the digest source, Deleting visibility, orphan volumes. **Every question below was resolved by DESIGN (2026-12-06, DD-1 to DD-9 accepted); the original question text is kept for traceability.**

- **OQ1. Who drives teardown once `current` points at a deletion revision.** *Resolved by DD-1 (ADR-0381, ADR-0389: the body stays through Deleting and is removed at completion, so every reader keeps its inputs), DD-5 (ADR-0385: `WorkloadLifecycle` drives teardown) and DD-6 (ADR-0386: listener-fact eviction after the purge).* Original: `managed_targets` is intents ∪ workloads named by `alloc_status` rows (`workload_lifecycle.rs:212`); a Deleting workload must stay a managed target until completion; listener-fact eviction before the purge strands the slot; a missing `/kind` reads as Service. Completion is last, after allocations, volume (with `--volumes`), VIP and `F`.
- **OQ3. `F` across a restart.** *Resolved by DD-6 (ADR-0386): `F` is rebuilt at boot from the body, which still exists while Deleting; release is decided from allocator state and retried.* Original: `F` is in memory, rebuilt at boot from the intent scan; a delete interrupted mid-teardown must still release both.
- **OQ4. Incarnation scoping.** *Resolved by DD-4 (ADR-0384): the head's allocation floor; Views are inert because their entries are keyed by allocation id.* Original: how rows and Views are scoped, whether a Deleted workload stays in `managed_targets`.
- **OQ5. Generations.** *Resolved by DD-3 (ADR-0383): the spec generation and the restart generation stay two counters; `/generation` is removed at completion.* Original: reconcile the spec `generation` with the restart `/generation` key.
- **OQ6. Describe and verb surface.** *Resolved by DD-9 (interface contract): `DELETE /v1/workloads/:id?volumes=bool`, NDJSON progress, `lifecycle` on the alloc-status response, 409 `workload_deleting` and `volume_requires_flag`; `job list` is unwired and its criterion is struck.* Original: wire shape for Deleting and Deleted, streaming, the delete output that names Routes.
- **OQ7. Volume erase shape.** *Resolved by DD-7 (ADR-0387): `presence` and `reclaim` on `VolumeBacking`, the kernel exclusive claim, no persistent marker, the `--volumes` request recorded in the deletion revision (DD-8), a Quint model, and the stuck-delete limitation tracked as #398.* Original: port methods, where `reclaiming` lives, recording and re-reading the request, erase bound, status row, Quint model.
- **OQ8. GC branch coverage.** *Resolved by DD-5 (ADR-0385): Pending launches end through the existing lane supersession; Pending and Draining rows are waited on, not stopped.* Original: the GC branch stops Running rows only.
- **OQ9. Audit record.** *Resolved by DD-8 (ADR-0388): the `DeletionRequested` revision plus the head's `deleted_at`, actor `Unattributed`.* Authority itself (#81) stays a recorded limitation.
- **OQ10. History retention.** *Resolved by DD-1 (ADR-0381): history is bounded at 12 rows and the head persists as a tombstone, so a deleted id reads as deleted indefinitely and never as unknown; the tunable knob is #180's.* Original: how a deleted workload reads once its deletion revision is evicted.

## `[REF]` Scope limitations (DISCUSS inventory; the DESIGN table below supersedes it)

Each limitation names where it is pinned and the existing issue that tracks it.

| Limitation | Where pinned | Issue |
|---|---|---|
| Deleting a workload whose volume sits on another node, or after node loss, is not handled; Phase 1 is single-node | D2, US-WD-3 | #366 (open) |
| One volume per workload is erased | US-WD-3 | #364 (open) |
| A workload with a volume cannot be deleted without `--volumes`; volumes are not listable, nameable or erasable on their own | D14, US-WD-3 | #396 (open; lifts the refusal) |
| Spec history is kept under a fixed bound with no operator knob | D10, OQ10 | #180 (open) |
| Deletion audit actor is `unattributed` | D16 | #265, #81 (open) |
| The deletion audit record has no operator read surface: it is the `DeletionRequested` revision, and nothing reads it back to an operator until #265 | D16, DD-8 | #265 (open) |
| A data directory holding workload bodies written before the head exists is not supported (no head, no migration) | DD-1 | none required: the single-cut greenfield rule (delete the data directory), as for rkyv envelopes; not a deferral |
| `F` release is node-local; cross-node consistency | US-WD-5 | #388 (open) |
| Terminal rows of live workloads are not retired | Out of scope, R4 | #320, #337 (open) |
| Any client that reaches the operator endpoint can delete any workload | OQ9 | #81 (user-ruled open per operator-tcp-tunnel), #269 |
| **Closed (refuse-delete-of-a-routed-service, 2026-12-28) by ADR-0424/0425:** a delete of a workload a Route names is refused with 409 `workload_named_by_route`, so a delete no longer leaves a dangling Route, and `overdrive route withdraw <ROUTE-ID>` withdraws a Route. Text below is the gap as it stood when this feature shipped: a dangling Route is withdrawn only by `DELETE /v1/routes/:id`; no CLI verb | R3 | #355 (open only for the gateway status verb) |
| **Known gap (closed 2026-12-26 by `gateway-upstream-identity-pinning`; text below is the gap as it stood when this feature shipped):** a deleted Service's public Route can reach another workload through a recycled VIP. The gateway keeps the frontend it resolved for a Route and re-evaluates only on Route-set, certified-key and identity changes, not when a workload head becomes `Deleting` or `Deleted`; requests dial the frozen VIP:port; the VIP allocator reuses a freed VIP immediately; the connector does not pin the upstream Service identity. Deploy `A` with a Route, delete `A` (the Route stays declared, R3), deploy `B` that is allocated `A`'s VIP on the same port: `A`'s public traffic reaches `B`. The `ServiceAbsent` answer for a non-`Declared` head (DD-9) covers only a fresh `evaluate`, not the frozen frontend. Operator docs name this limitation. The Route-left-declared precondition (R3) no longer holds: ADR-0424/0425 refuse the delete while a Route names the workload (refuse-delete-of-a-routed-service, 2026-12-28). | R3, DD-6, DD-9 | #423 (closed by `gateway-upstream-identity-pinning`, 2026-12-26: the connector refuses a selected backend that is not the Route's Service; see [evolution record](../../evolution/2026-12-26-gateway-upstream-identity-pinning.md)) |
| Observation rows of deleted workloads are not reclaimed | D15 | #320, #337 (open) |
| Withdrawing one exposure while the Service runs | Out of scope | #380 (open) |

Each limitation above has an issue. DESIGN adds #397 (split from #180) and #398 (stuck delete, no volume pool); see the DESIGN limitations table. Proposed housekeeping, for the user: a comment on #211 recording the source corrections table (its text predates `/v1/workloads`, R-76 and ADR-0322), and a check of the "ADR-0220" citations in #320 and #337.

## `[REF]` Definition of Done (9 items)

1. Every story's UAT scenarios pass through real `serve` + `deploy` + the verb (D12).
2. All supporting tests pass: unit, proptest, seeded `overdrive-sim` invariants (seed printed), `Sim*`-port Tier 1 tests, `integration-tests` lane.
3. Real-kernel evidence for the volume erase on the native metal host (Tier 3, K5). For the dataplane purge the evidence is Tier 1 plus the finalize EDD capture (user ruling 2, 2026-12-07; no Tier-3 `bpftool` test). An EDD expectation for the CLI surface, captured and reviewed by a different agent.
4. Quint specification and conformance driver for the volume reclaim protocol (slice 03), checks recorded.
5. Placement declarations for every new integration test; no `.feature` files.
6. Docs: `website/content/docs` pages and a blog post, EDD captured first (`finalize.md`).
7. The volume feature-delta's entry contract E1-E3 is traced to a test each; E2 as amended by DD-7 (exclusive claim, zero, release, remove; no persistent marker, the approved deviation), so no test asserts a `reclaiming` marker.
8. `released_for_deletion` is deleted; no hand-listed sibling-key set exists (D4, D10).
8a. The no-`--volumes` refusal, the `--volumes` no-op and the "never another workload's volume" property each have a test (D14, K6); the deletion revision, `current` pointer, incarnation scoping and audit record are covered (D10, D15, D16).
9. Reviewers: adversarial and subtractive review after each slice before the next (project practice).

## `[REF]` Definition of Ready validation

| DoR item | US-WD-1a | US-WD-1b | US-WD-2 | US-WD-3 | US-WD-4 | US-WD-5 | US-WD-6 |
|---|---|---|---|---|---|---|---|
| Problem in domain language | PASS | PASS | PASS | PASS | PASS | PASS | PASS |
| Persona specific (Ana, herdr-box / dns-resolver) | PASS | PASS | PASS | PASS | PASS | PASS | PASS |
| 3+ domain examples, real data | PASS | PASS | PASS | PASS | PASS | PASS | PASS |
| 3-7 UAT scenarios | PASS (3) | PASS (5) | PASS (4) | PASS (7) | PASS (6) | PASS (5) | PASS (5) |
| AC derived from UAT | PASS | PASS | PASS | PASS | PASS | PASS | PASS |
| Right-sized | PASS (~1.5 days; split from US-WD-1, ruling 4) | PASS (~1.5 days) | PASS | FLAG: Quint obligation; not split | PASS | PASS | PASS |
| Technical notes / constraints | PASS | PASS | PASS | PASS | PASS | PASS | PASS |
| Dependencies tracked | PASS | PASS | PASS | PASS (#396 named) | PASS | PASS | PASS |
| Outcome KPIs | PASS | PASS | PASS | PASS | PASS | PASS | PASS |
| `job_id` (J-OPS-008) and Elevator Pitch | PASS | PASS | PASS | PASS | PASS | PASS | PASS |

**DoR status: PASSED for US-WD-1a, 1b, 2, 4, 5 and 6; US-WD-3 carries one standing FLAG (right-sizing: it holds the Quint obligation and was not split), so the table does not read as fully passed.** The US-WD-1 size flag was cleared by the 2026-12-07 split. R1-R5 are decided, so no ruling blocks handoff to DESIGN. The per-wave peer review was not run (optional); the mandatory consolidated review fires at the end of DISTILL.

## `[REF]` Wave decisions summary

- D1-D16 locked above; R1-R5 decided by the user, 2026-12-06. Walking skeleton: brownfield, slices 01a and 01b (US-WD-1 split by ruling 4, 2026-12-07; rulings 2 and 3 of the same date are recorded in Changed assumptions).
- Scope Assessment: PASS with a cross-cutting flag.
- Upstream changes: none (no DISCOVER/DIVERGE). Source corrections above are corrections to the issue text, not to a prior wave.
- Risks: no validated job (minted from issue and code); the #320 boundary (observation rows left in place, D15); a volume stranded if a user bypasses the refusal (none known; #396 lifts it deliberately); erase time for large volumes; a delete interrupted at any stage (D11); J-OPS-003's text still names #211 as the unserved verb and is unchanged.

---

# DESIGN (Morgan, 2026-12-06) — decisions DD-1 to DD-9 accepted

> Status: **Accepted (2026-12-06, user approval of DD-1 to DD-9)**. Paradigm: object-oriented, ports-and-adapters (CLAUDE.md). Style: the existing modular monolith; this design adds no crate and no process. ADRs 0381-0389 each record one decision; this section pins the interface contracts they link to.

## `[REF]` User approval

**User approval (2026-12-06): DD-1 to DD-9 approved as recommended** (ADR-0381 to ADR-0389 and the DD-9 interface contract). Rulings:

- **DD-7:** the persistent `reclaiming` marker from #211's entry contract E2 is dropped. Approved deviation from E2 (see Changed assumptions).
- **DD-9:** both small additions are kept: `tunnel_workload` refuses a Deleting id, and the gateway answers `ServiceAbsent` for a head that is not `Declared`. The US-WD-1b acceptance criterion "`overdrive job list` no longer lists it" is struck (`job list` is unwired); see Changed assumptions.
- **V-WD-1** (`BLKZEROOUT` throughput): skipped; it affects only how long Deleting lasts.
- **Test support (user ruling 1, 2026-12-07):** `ServerHandle::hydration_read_ports()` is approved test support, compiled only under `cfg(any(test, feature = "integration-tests"))`. It returns read-only clones of the instances `AppState` holds and the composition lends to hydration; it is not production surface and DESIGN pins no signature for it.
- **Post-DISTILL pins (2026-12-07):** the pins added after DISTILL began (the Acquirers order and its rollback rule, the variable-to-accessor table, the wire formats, `BootAdapters.volume_pool`, `IntentKey::is_lineage_key` on raw bytes, the two-hop read of the declared spec, the dropped incarnation id, the dropped `deletion` field of `CompleteWorkloadDeletion`) are details that work out DD-1, DD-2, DD-4, DD-5, DD-6, DD-7 and DD-9 within the scope the user approved on 2026-12-06. None changes an approved decision's owner, state meaning, persistence or rejected alternatives; none adds scope.
- **Issues:** #180 was split; its items 1 to 3 are now **#397**. New issue **#398** ("Cancel or force a workload delete that cannot complete (stuck volume erase, no volume pool)") covers the stuck-delete and `PoolUnavailable` limitations. History retention fixed at 12: #180 (the operator knob), already tracked.
- **User approval (2026-12-20):** (1) teardown retry backoff grows with the persisted attempts (schedule table, no attempt cap; DD-6 and DD-7 pacing); (2) the zero pass holding a convergence slot is recorded as an exposure tracked by #260 (DD-7); (3) the delete stream has no client time limit and the delete CLI wording is pinned (DD-9). These work out DD-6, DD-7 and DD-9 within the approved scope and add no new limitation: the stream end is the server's `streaming_cap`, a property of the observing stream, not a cap on the delete.
- **User decisions (2026-12-21):** (1) the recycled-VIP Route reach is a known gap and is not fixed in this feature; it was tracked by #423 (closed 2026-12-26 by `gateway-upstream-identity-pinning`, [evolution record](../../evolution/2026-12-26-gateway-upstream-identity-pinning.md)) and recorded in "Scope limitations" (the gateway keeps its resolved frontend, the allocator reuses a freed VIP at once, the connector does not pin the upstream Service identity; the DD-9 `ServiceAbsent` check covers only a fresh `evaluate`). (2) The purge wake latency is accepted: only the `PurgingService` to `ReleasingAddresses` hop and the claim-held erase wait can add up to one 30 s resync period (see Pacing under DD-6 and DD-7). Neither adds scope beyond the approved decisions.
- 2026-12-08: `ControlPlaneError::WorkloadDeleting { workload_id, remaining }` added as the typed error behind the pinned 409 `workload_deleting` body (detail within DD-9).
- 2026-12-08: the Acquirers **holder rule** (a create registers as a holder of its `F` and VIP before acquiring; a rollback releases only as the last holder; in-process, never persisted) closes a rollback race found in the delivered slice. It is a detail that works out DD-2 and DD-6 within the approved scope. It does not change an owner, a state meaning, persistence or a rejected alternative: `Require` stays the only guard of the head (ADR-0382's rejected per-workload mutex stays rejected), the deletion stages and ADR-0386 are untouched, and no port or wire surface is added. It adds no scope; no deferral is written.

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
| DD-4 | **An incarnation is the head's `alloc_floor` (no incarnation id).** A row belongs to the current incarnation iff its allocation index is at or above the floor; completion raises the floor above every row of the deleted incarnation. Views are inert (alloc-keyed), not reset or deleted; no row is deleted. | 0384 | `incarnation` field on `AllocStatusRow` and every row family (envelope bump, stamping at every writer); reset or delete Views (needs a pruning mechanism nobody calls) |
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
| D15: "incarnation id scopes observation rows and Views" | The scope is the head's alloc floor (DD-4); Views need no scoping because their entries are keyed by allocation id. No incarnation id is minted or stored: nothing would read it. |
| ADR-0073 / the DISCUSS inventory: `workloads/<id>/generation` is "monotone by design, never deleted" | The restart counter is removed with the other live siblings in the completion transaction and starts at 0 for a new incarnation (DD-3). Nothing reads an old value: the ledgers it is compared with are keyed by allocation id. The "never deleted" sentence in `rust.md` § key-prefix precedent describes the pre-deletion system. |
| US-WD-1 AC "`overdrive job list` no longer lists it" | Struck: not measurable, the verb is unwired (user ruling 2026-12-06, DD-9). The elevator pitch and UAT lines that named it are struck too (2026-12-07). |
| DISCUSS revision 2026-12-07 (final review gate round 1; rulings 2, 3, 4 and the DISCUSS findings): rows below quote the superseded DISCUSS text. | |
| US-WD-3 AC "marks the volume `reclaiming` before erasing", R2 "claim, mark `reclaiming`, zero, remove", slice-03 "`reclaiming` before erase", US-WD-3 pitch "`Deleting: volume reclaiming`" | Follow DD-7 (approved deviation from E2): exclusive claim, zero, release, remove; no persistent marker. What remains while erasing is the stage `erasing_volume` in describe and in the stream. DoD 7 traces E2 as amended. |
| US-WD-4 AC1 and DoD 3 "asserted with `bpftool map dump` on a real kernel (Tier 3)"; K2 "per-item assertions … (`bpftool map dump`, allocator ports, `lvs`)" | Narrowed to Tier 1 plus the finalize EDD capture (user ruling 2, 2026-12-07). Reason: the purge path is unchanged existing code and `programmed_service_view_equivalence.rs` checks `SimDataplane` against the real adapter. The volume-erase Tier-3 evidence (K5) is unchanged. |
| US-WD-4, "the gateway answers `ServiceAbsent` for a non-Declared head" implied an end-to-end check | Covered by a resolver unit test in `overdrive-gateway`, not an end-to-end test (user ruling 3, 2026-12-07). |
| US-WD-1 as one story and one slice ("slice 01 … ~3 days") | Split into US-WD-1a / slice 01a (head, revisions and guarded transitions, visible through describe and the existing submit/stop refusals) and US-WD-1b / slice 01b (the delete verb, its stream, describe-after-delete), ~1.5 days each (user ruling 4, 2026-12-07). Slice briefs renamed, dependencies and priority order updated. |
| US-WD-5 and US-WD-4 premise: "the release needs the digest, which `read_job` loses once the intent is withdrawn"; "ServiceLifecycle hydrates empty and writes nothing" | False under DD-1: the body stays through Deleting, so the digest stays readable and `ServiceLifecycle` and `ServiceMapHydrator` keep their inputs. The real defects remain: no delete path reaches the release, and the act-once View marker. US-WD-5 AC now reads as an outcome ("the VIP is released after a delete"), not a digest source. |
| US-WD-1 technical note "after the history retention bound a deleted id may read as unknown"; OQ10 | Struck. The head is a tombstone forever (DD-1): a deleted id reads as deleted indefinitely; only history rows are bounded. |
| US-WD-6 AC1 "any lifecycle state (Pending, waiting for capacity, waiting for a claim, Running, Draining, crash-backoff, stopped)" | Narrowed to the states the Sim can produce (Pending behind a volume claim, Running, crash-backoff, stopped). Draining and waiting-for-capacity are covered only by the pure planner property over observed rows, a unit proxy (review M3). The pitch no longer promises a capacity wait. |
| D15 and R4: "every create mints a system incarnation id" | Phrased as an outcome: a same-id redeploy inherits nothing from the deleted incarnation. The mechanism (the head's allocation floor) is DESIGN's. |
| US-WD-1 UAT 2, slice 01 and D10: live keys "removed" by the delete | Removed at completion (see the first row of this table); during Deleting they stay. |
| US-WD-6 AC "`workload restart` and `deploy` on a Deleting id are refused" | Also `tunnel` (DD-9, approved). A scenario was added. |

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
| `plan_teardown`, `remaining_stages`, `remaining_teardown_stages` | **P** | return-only; property tests (idempotent re-plan, no re-emission of a satisfied stage, public entry point agrees with the planner). |
| `ReleaseServiceVip`, `ReleaseServiceFrontend` executors | **B** | remove this workload's VIP entry / `F` / listener facts only; universe = all allocator entries and facts; assertion = set difference is exactly this workload's. |
| `ReclaimWorkloadVolume` / `VolumeBacking::reclaim` | **B** | one logical volume (`ovd-<hash(id)>`); universe = every LV in the pool; assertion = LV list diff is that one name (Tier-3 `lvs`; `SimVolumeBacking` pool map in Tier 1). |
| `CompleteWorkloadDeletion` executor | **B** | writes the head; deletes the body and non-lineage siblings of this id; evicts nothing (completion appends no revision); universe = the intent store; assertion = key diff limited to `workloads/<this id>/…`. |
| `ServiceLifecycle`, hydrator | unchanged shapes | the hydrator's `managed_targets` change is a read. |
| Read ports (`VolumeFacts`, `FrontendAddrView`, existing views) | **P** (no write method) | n/a |

**D13 (deleting one workload touches nothing owned by another)** is an unbounded-preservation property: universe = every other workload's head, body, siblings, revision rows, allocator entries, listener facts, `F`, dataplane entries, in-scope observation rows, and every LV other than this workload's. Oracle: a two-workload production-composition test (`run_server`, deploy two Services, one with a volume, delete one) asserts before/after set equality over that universe at each stage and at completion (Tier 1 through the ports; Tier 3 adds `lvs` and `bpftool map dump`).

## `[REF]` Interface contracts (pinned; internal structure is the crafter's)

### Lineage types (`overdrive-core`, new module `aggregate::lineage`)

```
IntentKey::for_workload_head(&WorkloadId) -> IntentKey                  // workloads/<id>/current
IntentKey::for_workload_revision(&WorkloadId, &ContentHash) -> IntentKey // workloads/<id>/revisions/<lowercase hex>
IntentKey::workload_revision_prefix(&WorkloadId) -> IntentKey           // workloads/<id>/revisions/
IntentKey::is_lineage_key(key: &[u8]) -> bool   // associated fn on raw stored key bytes, like `is_canonical_workload_record`: true iff `key` is `workloads/<id>/current` or `workloads/<id>/revisions/<non-empty>`; false for the body, every other sibling and any key outside `workloads/`

pub struct AllocFloor(u32);                  // newtype; Display/FromStr/serde per rust.md
impl AllocFloor { pub const ZERO: Self; pub fn owns(&self, id: &AllocationId) -> bool;
                  pub fn raised_above(self, rows: impl Iterator<Item=&AllocationId>) -> Self }
impl AllocationId { pub fn attempt_index(&self) -> Option<u32> }          // the `alloc-<workload>-<N>` suffix

pub enum LifecyclePhase { Declared, Deleting, Deleted { deleted_at: UnixInstant } }   // as_str on the enum
pub struct WorkloadHead { pub generation: u64, pub revision: ContentHash,
                          pub phase: LifecyclePhase, pub alloc_floor: AllocFloor }  // the floor alone scopes an incarnation; no incarnation id exists
pub enum WorkloadRevisionBody {
    Declared { intent: Bytes },                                           // WorkloadIntent::archive_for_store output
    DeletionRequested { declared: ContentHash, request: DeletionRequest },   // `declared` = the Declared revision's key hash
}
pub struct WorkloadRevision { pub generation: u64, pub body: WorkloadRevisionBody }
pub struct DeletionRequest { pub actor: DeletionActor, pub requested_at: UnixInstant, pub volumes: bool }
#[non_exhaustive] pub enum DeletionActor { Unattributed }                 // #81 adds the attributed variant
pub const WORKLOAD_REVISION_RETENTION: usize = 12;                        // #180 owns the tunable

// Pinned 2026-12-09 (gap found in DELIVER inside DD-5/DD-9). One enum, in `aggregate::lineage`; it is also the wire type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TeardownStage { EndingAllocations, PurgingService, ReleasingAddresses, ErasingVolume }   // declaration order = render order
impl TeardownStage { pub const fn as_str(self) -> &'static str }          // the snake_case literals pinned under DD-9
```

**No `IntentKey` constructor from raw stored bytes is added.** The completion executor and every scan site hold keys as `&[u8]` (the scan result type), and the predicate takes that form, the precedent `is_canonical_workload_record(key: &[u8])` set. A validating `IntentKey::from_bytes` would add a public constructor with no caller and a way to mint a key that skips the id grammar; a non-validating one would be a hole in the "one constructor per key shape" SSOT. The failure the byte form prevents: a hand-enumerated sibling list at the completion scan (`rust.md` § key prefix). Tests of `is_lineage_key` on arbitrary siblings pass byte slices.

Persistence: head and revision are rkyv-persisted, each in a `VersionedEnvelope` (ADR-0048, V1, golden-bytes fixture each); the head's `generation` is monotone for the life of the id (the head is never evicted). **Revision identity:** a revision's key hash is the SHA-256 of its own archived `WorkloadRevision` bytes (generation included), so two Declared revisions of byte-identical specs (delete, then redeploy the same file) are distinct rows and a row is never rewritten. The VIP digest is `spec_digest` of the Declared revision's intent, read from that row (the body holds the same intent). **Two-hop read of the declared spec.** A head in `Declared` names the Declared revision directly (`head.revision`). A head in `Deleting` or `Deleted` names the `DeletionRequested` revision, whose `declared` field names the Declared revision: the declared spec (and so the digest, kind, listeners and declared volume) is read head → `DeletionRequested.declared` → Declared revision's intent, and the deletion request (`volumes`, `requested_at`) from the `DeletionRequested` row. Every reader that needs `spec` or `dreq` (the Deleting branch, the submit rollback below, the conformance projection) follows these two hops and no other; eviction never removes the row either hop names. Eviction removes the lowest-generation rows beyond the bound in the same transaction as the append, through one builder, on the two revision appends (create and delete); completion appends no revision and evicts nothing, since with both appends evicting the row count never exceeds the bound (user ruling 2027-01-02). It never removes the row the head names or the Declared revision a `DeletionRequested` row names: the appended row carries the highest generation and the withdrawn Declared row is the newest existing row, so that guarantee follows from the generation order. Pre-existing bodies without a head are not supported: the single-cut greenfield rule applies (delete the data directory), as for rkyv envelopes.

Behavior contract (head transitions; every one is one `txn` led by `Require { head key, expected: <bytes read> }`):

| Transition | Writes (same txn) | Precondition |
|---|---|---|
| create (no head) | body, kind, head `{generation 1, phase Declared, alloc_floor ZERO}`, Declared revision | `Require(head == None)` |
| create (head Deleted) | body, kind, head `{generation+1, Declared, alloc_floor = the head's floor}`, Declared revision, eviction beyond the bound | `Require(head == read bytes)` |
| same bytes, head Declared | none (`Unchanged`) | |
| other spec, head Declared | none (409 `conflict`, as today) | |
| submit, stop, restart, tunnel, head Deleting or Deleted | none (409 `workload_deleting` while Deleting; stop/restart/tunnel on Deleted answer 404 `not_found`, as for any undeclared id) | |
| delete (head Declared) | `DeletionRequested` revision, head `{generation+1, revision = the deletion revision's hash, Deleting, same alloc_floor}`, eviction beyond the bound | `Require(head == read bytes)` |
| delete (head Deleting) | none (`AlreadyDeleting`, whatever `volumes` the repeat carries; the first request's value stands and is reported) | |
| delete (head Deleted) | none (`AlreadyDeleted`) | |
| stop (head Declared) | `/stop` | `Require(head == read bytes)`, `Require(/stop == None)`; `/stop` present at the read decides `AlreadyStopped` with no transaction; a `Conflict` re-reads and re-decides, so two concurrent stops report `Stopped` once |
| restart (head Declared) | as today (`IncrementU64` `/generation`, delete `/stop`) | additionally `Require(head == read bytes)` |
| complete (head Deleting) | head `{generation+1, revision unchanged (still the deletion revision), Deleted { deleted_at }, alloc_floor raised}`, delete body and every non-lineage sibling of the id (scan classified by `is_lineage_key`) | `Require(head == read bytes)` |

`TxnOp::Require { key: Bytes, expected: Option<Bytes> }`: every `Require` is evaluated against the state visible when the write transaction begins, before any write; one failure returns `Ok(TxnOutcome::Conflict)` with no write and no watch event. An empty-batch `Require` set commits as before. Callers never retry blindly: on `Conflict` the handler re-reads and re-decides (a second conflict returns 409 `conflict`). The `txn` rustdoc and the restart handler's "no Conflict path" comment change with it. This is the first producer of `TxnOutcome::Conflict` (ADR-0073 noted it unproduced).

### Actions (`overdrive-core::reconcilers::Action`, three new variants)

```
ReleaseServiceFrontend { workload_id: WorkloadId, correlation: CorrelationKey }   // FrontendAddrAllocator::release(<id>.svc...) and ListenerFactStore::remove_workload; both in-memory, idempotent
ReclaimWorkloadVolume  { workload_id: WorkloadId, correlation: CorrelationKey }   // VolumeBacking::reclaim
CompleteWorkloadDeletion { workload_id: WorkloadId, correlation: CorrelationKey }
```
`Action::ReleaseServiceVip { spec_digest, correlation }` is unchanged. `CompleteWorkloadDeletion` executor: read the head; if its phase is not Deleting, no-op `Ok`; otherwise compute `next floor = floor.raised_above(rows of this workload)` from the observation store at execution time and commit the completion transaction under `Require(head == bytes read)`. It re-checks only the head, by design (nothing re-acquires while Deleting; every stage was re-decided on the tick that emitted it). Correlation keys derive from `(workload, the head's deletion revision hash, purpose)`, read from the head by the planner, so a re-emitted action is the same effect. The action carries no deletion hash and the executor does not compare one: the only failure such a check would defend is a completion action of an earlier deletion landing on a later Deleting head of the same id. That cannot occur: actions are not persisted (a crash drops them), the target's lane awaits one dispatch before the next hydration (A5), and while the head is Deleting its only writer is this executor, so a Deleted → redeploy → delete cycle cannot fit between an emission and its dispatch. A repeated or late action meets a `Deleted` (or `Declared`) head and is a no-op.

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

Mechanism bound (kernel facts, `path:line @ v7.0`, read in `vendors/linux`): the host adapter opens the dm node `O_RDWR|O_EXCL` (`block/fops.c:656-659,682-683`, `block/bdev.c:563-573,608-610`: a second exclusive open gets `EBUSY`), zeroes with `BLKZEROOUT` in bounded ranges (`block/ioctl.c:224-251`: needs write mode, 512-byte alignment, passes `NOUNMAP|KILLABLE`, no `NOFALLBACK`; `block/blk-lib.c:285-289,312-324`: falls back to explicit zero-page writes, so success means every byte of the range reads zero; `dm-linear.c:61-64` forwards write-zeroes), releases the fd, then `lvremove -f` (`drivers/md/dm.c:371-372`, `dm-ioctl.c:998-1010`: a dm device with `open_count > 0` is not removed, `EBUSY`; a concurrent probe can briefly hold it, so `Err` is retried by the planner's pacing, never by an in-adapter loop). Each lvm command has its own deadline (the existing `run_until`); a zero range is one blocking ioctl and carries none; the whole erase has no wall bound by design (it is size-proportional). Bound and exposure: a hung block device, an undrained dead-VMM claim or a persistent lvm failure leaves the id in Deleting at stage `ErasingVolume`, visible in describe and in the stream; there is no cancel or force path (the appliance has no operator, and a forced removal would break the zero-before-release postcondition). It is the existing "a hung lvm command is not aborted" exposure plus a new limitation, tracked as #398. Admission exposure: `reclaim` runs inside the evaluation's awaited dispatch with no wall bound, so a zero pass holds one of the `CONVERGENCE_MAX_IN_FLIGHT` (8) convergence slots for its whole duration and blocks every other evaluation of the same `workload/<id>` target until it returns. The cost is size-proportional and bounded by the one in-flight erase per Deleting workload; bounding an awaited dispatch is #260 (its comment covers a dispatch that holds a slot and blocks same-target evaluations), and this design adds no mechanism of its own for it. Shutdown cancels at a range boundary (cooperative flag; `rust.md` § abort) and the next boot re-runs `reclaim` from the start.

### Hydration ports (`HydrationContext`, two new read-only ports; each has a `Sim`/in-memory impl)

```
trait FrontendAddrView { fn frontend_of(&self, name: &MeshServiceName) -> Option<Ipv4Addr>; }  // impl on FrontendAddrAllocator (in-memory, deterministic: the real type serves DST)
volumes: &dyn VolumeFacts
```
Existing ports reused as read inputs: `ServiceVipView::assigned_vip(digest)`, `ListenerFacts::fact_for(service_id)`, `ProgrammedServiceView::programmed_fingerprint(frontend)`, `ObservationStore::{alloc_status_rows, service_backends_rows}`.

### Composition of the volume pool into the deletion path (composition root)

The failure this prevents: a deletion path whose pool exists only because a test hands it in, so that production `serve` hydrates `volumes` or executes `ReclaimWorkloadVolume` against nothing (a delete with `--volumes` that never erases), or a second, drifting pool handle.

Pinned: the node's volume pool is probed **exactly once per boot, from one `volume_pool: Arc<dyn VolumePoolProbe>` that is a field of `BootAdapters`** (moved there from `VmAdapters`; `VmAdapters.volume_pool` is removed, single-cut). The real probe runs at the first composition step that needs the result:

The probe is one silent, boot-refusing function, `probe_volume_backing`: a present but broken pool refuses the boot (`health.startup.refused`, reason `volume_backing.probe`), an absent pool returns `None`. It never logs the absence. Two call sites use it:

- `run_server` composes its `VmDriver` before `boot_server`, so it calls `probe_volume_backing` on `boot.volume_pool` itself, hands the backing to `compose_vm_driver`, and replaces `BootAdapters.volume_pool` with a crate-private, already-settled `VolumePoolProbe` (`ProbedVolumePool`) whose `probe()` returns that same result (`Ok(Some(backing))` or `Ok(None)`; a probe failure refuses the boot before the replacement, so the settled adapter never returns `Err`). The settled adapter is not public API and no signature changes.
- `boot_server` calls `probe_volume_backing` on the slot it receives. On the `run_server` path that is the settled replay; on `run_server_with_obs_and_driver` and `_drivers` it is the caller's unprobed `BootAdapters.volume_pool`.

On both paths the underlying pool is probed once. `boot_server` is the only site that announces absence: when its probe returns `None` it logs `volume_backing.not_composed` inline, once per boot. No separate announcing function exists. `boot_server` delivers the one result to all three consumers:

1. the `VmDriver` composition (`compose_vm_driver`'s `volumes`, as today);
2. `AppState.volume_backing: Option<Arc<dyn VolumeBacking>>`, the node's one pool handle (`None` exactly when no pool is composed; `AppState` has no second pool field). `build_hydration_context` lends `HydrationContext.volumes` from it: the backing upcast to `&dyn VolumeFacts` (`VolumeBacking: VolumeFacts`; trait upcasting is stable since Rust 1.86, the workspace toolchain is 1.95), or `&NoVolumePool` when it is `None`. `volumes` stays a required `HydrationContext` field and is never absent;
3. the action shim's `ReclaimWorkloadVolume` executor, which reads the same `AppState.volume_backing`. The planner never emits the action for `PoolUnavailable`, so a `None` executor receiving it is a planner defect and fails the action with `ShimError::VolumePoolAbsent { workload_id: WorkloadId }`, never a silent success.

Because the hydration port and the executor read one field, "the hydrating pool and the reclaiming pool are the same instance, and `NoVolumePool` is lent exactly when the executor has none" holds by construction, not by a boot-time invariant.

**Failure channels of the volume erase** (the typed error taxonomy; each keeps its cause, none is flattened to a string at the shim or `Internal`):

| Failure | Channel | Shape |
|---|---|---|
| `VolumeBacking::reclaim` returns `Err` (`Held`, `PoolCommand`) | `ReclaimWorkloadVolume` executor | `ShimError::VolumeReclaim(#[from] VolumeBackingError)`. The volume is left as the pool reports it; the planner's pacing (`attempts`, `last_attempt_at`) re-emits on a later tick. |
| `ReclaimWorkloadVolume` dispatched with no pool composed | `ReclaimWorkloadVolume` executor | `ShimError::VolumePoolAbsent { workload_id }` (a planner defect, not a state an operator reaches). No existing `ShimError` variant names it: `GatewayIdentityDisabled` is the gateway's, and a pass-through of `VolumeBackingError` would invent a pool error for a pool that does not exist. |
| `VolumeFacts::presence` returns `Err` during `hydrate_actual` | hydration | `HydrateError::VolumeRead(String)`, the `Display` of the `VolumeBackingError`, the same payload shape as `IntentRead`, `ObservationRead` and `DataplaneRead`. The evaluation ends with no View write and no dispatch, and the next resync pass re-evaluates; a failed report is never read as `Absent`. `VolumePresence::PoolUnavailable` is a successful answer, not an error, so it has no `HydrateError` variant and does not use this one. `HydrateError` converts to `ControlPlaneError::Hydrate` through the existing pass-through (see "Error projection"). |

A boot refusal (`volume_backing.probe`) is unchanged. `run_server_with_obs_and_driver` and `_drivers` gain **no** parameter: both reach `boot_server` with a `BootAdapters`, so a caller-built driver registry still gets its pool for hydration and reclaim from the same `BootAdapters.volume_pool` that the composition root owns. A test supplies a `SimVolumePoolProbe` in `BootAdapters` exactly as production supplies `LvmVolumePoolProbe`; it supplies nothing the composition root does not itself install. A test-only second parameter was rejected: it would let the deletion path run on a pool production never wires. The `VmDriver` a test builds by hand still takes its own handle from the caller; the pin does not change that, and the Tier-1 volume tests keep the driver and the `BootAdapters` probe over the same `SimVolumeBacking`.

### Test support (DISTILL's to shape, not pinned here)

Not DESIGN contract, by `CLAUDE.md` § "Implement to the design" (internal structure and test-support surface): the planner's signature and the `DeletionFacts` struct (crafter-owned internals; the pure property tests are written with the planner), and any read-only handle that exists only so a test can reach a port the composition built (for example reading `ServiceVipView`, `ListenerFacts` or `ProgrammedServiceView` through a booted server). DISTILL decides whether and how to expose such a handle; the one constraint is the projection rule above (the instance the composition root passed to `HydrationContext`). `remaining_stages(&DeletionFacts, &DeletionRequest) -> Vec<TeardownStage>` is the single decider and stays crate-private; its parameter type is likewise internal. What is pinned about it is the public entry point and the one hydration path in "Where `remaining` is decided and how the handler reaches it" below.

### The Deleting branch of `WorkloadLifecycle` (behavior; the planner is internal)

`hydrate_desired` reads the head. Phase `Deleting` hydrates `desired.job = None` (the workload is withdrawn for placement: nothing is placed, nothing restarts, the budget is untouched) and carries the `DeletionRequest` and the declared spec (kind, listeners, declared volume, digest). `hydrate_actual` filters this workload's rows with `head.alloc_floor.owns` and reads the facts below. `reconcile` emits, in this order of prerequisites, and every emission is re-decided each tick from observed state (nothing persists "done"):

| Stage | Satisfied when (observed) | Emits while unsatisfied | Prerequisite |
|---|---|---|---|
| `EndingAllocations` | no in-scope row is `Pending`, `Running` or `Draining` | `StopAllocation { Stopped{SystemGc} }` for each `Running` row (the existing GC arm). `Pending` and `Draining` rows emit nothing: a `Pending` row ends through lane supersession or boot reclamation, a `Draining` row through the worker | none |
| `PurgingService` (Service kind) | for every declared listener's `ServiceId`: the `service_backends` row is absent or has no backends, **and** `programmed_fingerprint` is `None` | nothing (`ServiceLifecycle` and `ServiceMapHydrator` converge; WL waits) | `EndingAllocations` |
| `ReleasingAddresses` | `fact_for` is `None` for every listener, `frontend_of(<id>.svc…)` is `None`, `assigned_vip(digest)` is `None` | `ReleaseServiceFrontend` (while a fact or `F` is held), `ReleaseServiceVip` (while the VIP is held **and no listener fact is held**) | `PurgingService` |
| `ErasingVolume` (applies iff `request.volumes` and the declared spec declares a volume) | `presence == Absent` | `ReclaimWorkloadVolume` while `Present`; nothing for `PoolUnavailable` (the stage stays unsatisfied: a workload whose volume the node cannot see is never completed) | `EndingAllocations` |
| completion | all applicable stages satisfied | `CompleteWorkloadDeletion` | all |

**Release order inside `ReleasingAddresses` (a detail of DD-6, pinned 2026-12-07).** When one tick finds a listener fact (or `F`) and the VIP both held, the planner emits the frontend release (`ReleaseServiceFrontend`: listener facts and `F`) and **no** `ReleaseServiceVip` on that tick. It emits `ReleaseServiceVip` only on a tick that observes `fact_for` is `None` for every listener. Reason: the purge and the fact eviction derive the `ServiceId` from the listener fact together with the VIP (G-4), so a released VIP with a fact still held strands the fact; the VIP is the last address released. `F` has no such coupling and is released with the facts. The spec's `TickRelVip` and `TickRelVipFail` require `not facts`.

Pacing (inputs only): for the stages that emit an action the View carries `attempts` and `last_attempt_at` per action; the retry deadline `last_attempt_at + teardown_backoff(attempts)` is recomputed each tick and `next_evaluation_at` returns it, so a failing allocator write or reclaim is not re-emitted at tick cadence. `teardown_backoff` is the teardown's own policy, separate from the restart policy `backoff_for_attempt`: an indexed schedule table over the persisted `attempts`, `1 s, 2 s, 5 s, 10 s, 30 s, 60 s`, with `attempts` beyond the last entry holding the last (60 s). The first retry is fast, for a transient `Held` claim or a probe briefly holding the device; the cap is a minute, so a delete finishes within about a minute of the claim draining and a persistently busy `lvremove` re-runs the whole-device zero pass at most once a minute rather than every second. There is no attempt cap: the delete keeps converging until the stage is satisfied (the way out of a delete that cannot complete is #398, cancel or force). The schedule is policy, not persisted state: only `attempts` and `last_attempt_at` are stored, so changing the table needs no migration. Every paced teardown action uses it (`ReclaimWorkloadVolume`; the frontend and VIP releases use the same table). The stages that emit an action chain at tick cadence through the runtime's immediate requeue. Two waits can add up to one resync period (30 s, ADR-0084) of latency: the `PurgingService` to `ReleasingAddresses` hop, because nothing wakes `WorkloadLifecycle` when the purge lands (the purge's last fact is a host read of the programmed fingerprint, which is not an observation row), and the erase while a claim is held. The NDJSON stream shows the purge stage during that wait. The user accepted this bound (2026-12-21); no new timer or poll is added. No View field records "released" or "erased". `managed_targets` keeps a workload whose head is `Deleting`; it drops a workload whose head is `Deleted` from the rows-derived half. `interests()` is unchanged. The pure function `remaining_stages(&DeletionFacts, &DeletionRequest) -> Vec<TeardownStage>` is the single decider of "what is left" for both the planner and the describe/stream surfaces.

### Where `remaining` is decided and how the handler reaches it (pinned 2026-12-09; within DD-5 and DD-9, no approved decision changes)

**Gap.** DD-5/DD-9 pin `remaining_stages` as the single decider of what describe, the NDJSON `progress` and the 409 `workload_deleting` body report, and pin `TeardownStage` as a wire type. They did not pin where the type lives or how a control-plane handler reaches a decider that lives in `overdrive-reconcilers`. DELIVER found the planner holding a private one-variant `TeardownStage` and the handler returning `remaining: Vec::new()` (`handlers.rs` in `alloc_status` and in the `workload_deleting` refusal), which renders as `none`, "only completion is left", for a workload still erasing a volume.

**P1. The stage enum lives in `overdrive-core`, once, and is the wire type.**
- `TeardownStage` is defined in `overdrive_core::aggregate::lineage` (the module that already owns `LifecyclePhase`, `DeletionRequest` and `WorkloadHead`) with the derives and `as_str` shown in "Lineage types". `overdrive-core` already carries utoipa wire enums (`transition_reason.rs`, `api/submit.rs`), so no new dependency and no domain-to-wire mapping exist. `overdrive-control-plane::api` re-exports it; the private planner enum and the `api.rs` definition are deleted in the same commit (single cut). The OpenAPI schema name, variants, order and literals are unchanged from DD-9.
- Failure prevented: two enums with a hand-written mapping, whose variant lists and order drift apart so the CLI, the 409 message and describe stop agreeing (the failure DD-9's spelling pin exists to prevent); and the reconcilers crate being unable to name the type the planner returns.

**P2. The decision stays in `overdrive-reconcilers`; the handler calls it. It does not move to core and no row is written for it.**
- `overdrive-reconcilers::workload_lifecycle` exports one function, the only public way to ask "what is left":

```
pub fn remaining_teardown_stages(desired: &WorkloadLifecycleState, actual: &WorkloadLifecycleState)
    -> Option<Vec<TeardownStage>>      // None iff desired.deletion is None (head not Deleting); Some(empty) = only completion is left
```
  It builds the private `DeletionFacts` from `actual`, reads the request and declared spec from `desired.deletion`, and calls the private `remaining_stages`. `plan_teardown` calls the same `remaining_stages`, so the planner and every surface evaluate one function over one state shape. The stage facts (listener `service_backends` rows, programmed fingerprints, listener facts, `F`, VIP, volume presence) are fields of the hydrated `WorkloadLifecycleState` (shape is the crafter's), populated by `hydrate_actual` and nowhere else.
- Justification. **One decider:** both consumers call `remaining_stages`; nothing re-derives a stage. **Hydration boundary (`reconcilers.md`):** the reconciler owns its hydration; the handler is a second caller of that hydration, not a second hydrator. Moving the planner to core would put a reconciler impl in the contract crate (ADR-0086 forbids it) and would still leave the fact-gathering to be copied. **Persist inputs, not derived state:** `remaining` is a pure function of observed state and is recomputed on every read. Persisting it (an observation row the reconciler writes, or a field on the head or View) caches an output of the planner; between ticks, and up to one 30 s resync period for the waiting stages, it would report a stage done or pending that observation no longer supports, and it would add a row, an envelope and a golden fixture for a read-only surface. Rejected for that reason, and because `reconcilers.md` § "A View decides when to act, never whether an effect is in place" forbids a record standing in for `actual`.
- Failure prevented by the single function: describe saying `none` or `ending_allocations` while the planner is still waiting on `erasing_volume`, or the 409 message and the NDJSON stream rendering a stage list the describe line does not.

**P3. The handler gathers inputs by running the reconciler's own hydration through the one `HydrationContext` builder.**
- In `alloc_status` (head `Deleting`), the stream's `progress` events, and the `workload_deleting` refusals (submit, stop, restart, tunnel), the handler takes the registered `workload-lifecycle` reconciler from `state.runtime`, locks `state.allocator` and `state.listener_facts` exactly as `resync_reconciler` does, builds the context with `build_hydration_context(state, &allocator, &listener_facts)` (the single projection of `AppState` onto the read-ports), calls the reconciler's `hydrate_desired` and `hydrate_actual` for target `workload/<id>`, drops the guards, and passes both states to `remaining_teardown_stages`. It reads no port itself and spells no stage-satisfaction rule. The refusals take `remaining` from the same call, replacing `Vec::new()`.
- Ports read, all through `HydrationContext` (none is a concrete `AppState` field): `IntentStore` (head, `DeletionRequested` and Declared revisions, per the two-hop read); `ObservationStore` (`alloc_status_rows`, `service_backends_rows`; the in-scope rows are filtered by `head.alloc_floor.owns`); `ServiceVipView::assigned_vip`; `ListenerFacts::fact_for`; `FrontendAddrView::frontend_of` (new, above); `ProgrammedServiceView::programmed_fingerprint`; `VolumeFacts::presence` (new, above). `hydrate_actual` also reads `GuestAttachmentView` as it does for every tick; the handler pays that read (describe is not a hot path) rather than a second, narrower hydration that could drift.
- Error projection: a `HydrateError` is never absorbed into an empty `remaining`. `ControlPlaneError` gains a dedicated pass-through variant `Hydrate(#[from] HydrateError)` (`rust.md` § never flatten a typed error to `Internal`), answered as 500. The handler answers 500 as well when `workload-lifecycle` is not registered (a composition defect, never a state an operator reaches).
- Freshness: the value is a point-in-time observation and may lag the planner's own tick by one hydration. It is advisory; nothing branches on it except the `none`-versus-stage text, and the delete itself completes from the planner's own decision, never from this read.
- Failure prevented: a second fact-gatherer in the handler whose view of "satisfied" drifts from the planner's (describe shows `none` while the planner waits, or the reverse), a handler reading `AppState` fields the DST harness cannot substitute, and a stage list that is empty because a read failed.

**Evidence.** Pure property test on `remaining_teardown_stages`: equals the stage list `plan_teardown` acts on for every generated `(desired, actual)` (the planner emits `CompleteWorkloadDeletion` iff the list is empty), `None` iff `deletion` is `None`. Production-composition acceptance (Tier 1, `run_server`, a Sim pool holding the volume): `describe` and the 409 body report `erasing_volume` while the volume is `Present`, and the stage drops when it is `Absent`; a failing `hydrate_actual` (injected through a driven port) answers 500, never `none`. Compile-time: `overdrive-core` and `overdrive-reconcilers` hold the only `TeardownStage` definition (a second definition is a grep-visible duplicate; the architecture check is the existing dst-lint and the one-definition review rule).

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
Wire formats. `TeardownStage` serializes as the snake_case strings `ending_allocations`, `purging_service`, `releasing_addresses`, `erasing_volume` (serde `rename_all = "snake_case"`; `TeardownStage::as_str` returns the same literal and is the primitive, per `rust.md` § label enums), and `remaining` lists stages in declaration order, so `progress`/describe/`workload_deleting` render one order. `DeleteOutcome` serializes `accepted`, `already_deleting`, `already_deleted`. `routes` in the response and in `accepted` is the list of Route IDs: the same `route_id` strings `POST /v1/routes` returns and `DELETE /v1/routes/{id}` takes, deduplicated and sorted ascending bytewise, empty when none; no other text per entry. A client branching on a Route reads it back by that id. The 409 `workload_deleting` body is the existing `ErrorBody { error, message, field }` with `error = "workload_deleting"`, `field = null`, and `message = "workload <id> is being deleted (remaining: <stages>)"`, where `<stages>` is the `remaining` stages' snake_case strings joined by `", "`, or `none` when every stage is satisfied and only completion is left. "The volume is still being erased" is exactly `erasing_volume` appearing in `<stages>`; no field is added to `ErrorBody`, and clients branch on `error` alone (the message is for humans, its template is pinned so tests and the CLI render it the same). The failure the pinning prevents: a CLI and a test disagreeing on a spelling the other cannot detect.
`volumes` in the response is the value recorded by the first accepted request. Errors (kebab/snake codes in `ErrorBody.error`): 404 `not_found` (never declared; the message lists the declared ids); 409 `volume_requires_flag` (declared volume, no `volumes=true`; the message names `--volumes`); 409 `workload_deleting` (submit, stop, restart and tunnel on a Deleting id; carries whether the volume is still being erased); 409 `conflict` (a second lifecycle conflict); 400 malformed id. A repeat delete never errors on a differing `volumes`. `routes` lists every Route whose `service_listener.service` is this workload, read from the `public-ingress/route-set` row; none is withdrawn (R3). Disconnecting from the stream never cancels the delete.

`GET /v1/allocs?job=<id>` gains `lifecycle: WorkloadLifecycleBody` (tag `state`, snake_case): `declared`; `deleting { requested_at, volumes, remaining: Vec<TeardownStage> }`; `deleted { deleted_at }`. For a Deleted workload the call returns 200 with that body and no rows (the head, not the body, answers the call), instead of 404; a never-declared id still returns 404. `GET /v1/workloads/:id` is unchanged (Deleting returns the spec; Deleted returns 404 `not_found`).

CLI: `overdrive workload delete <id> [--volumes] [--detach]` (new `WorkloadCommand::Delete`); `ApiClient::delete_workload`, `delete_workload_streaming`; `render::workload_delete_*`; exit status non-zero for every error above.

**The delete stream ends where the server ends it; the client sets no time limit (pinned 2026-12-20).** The stream only observes (a dropped stream cancels nothing). The server ends it at `streaming_cap` without `deleted` when the delete is still running, so the server is the one bound on the stream and a size-proportional erase (minutes to hours) outlasts it by design. The streaming request therefore carries no client total-request timeout and no ceiling of its own: the client-wide 30 s total timeout does not apply to it (the same shape as the tunnel client: connect timeout kept, no total timeout). A stream that ends cleanly without `deleted` is not an error: the delete was accepted and continues on the control plane, exactly as after `--detach`. The CLI prints the still-deleting text below and exits 0. A transport failure mid-stream (a chunk error, a reset) stays `CliError::Transport`, non-zero. No hardcoded client limit exists, so no scope limitation and no issue arise; the way out of a delete that does not finish is #398.

**CLI output (exact; `<…>` is substituted; `<id>` is the workload id).** Wording follows the sibling verbs (`Stopped workload '<id>'.`, `Restarted workload '<id>' …`): past tense for a finished fact, plain sentences, no parenthesised enum words. The earlier `(volumes: erase|keep)` suffix is dropped: it answered a question the operator did not ask, and `keep` read as "your volumes are kept" for a workload that has none (a workload with a declared volume is refused without `--volumes`). The recorded `volumes` flag stays visible in `describe` (`volumes: erase|keep`, pinned above).

| Surface | Exact text |
|---|---|
| stream `accepted`, `volumes` false | `Deleting workload '<id>'.` |
| stream `accepted`, `volumes` true | `Deleting workload '<id>' and erasing its volumes.` |
| stream `accepted`, `routes` non-empty | next line: `Routes still declared (not withdrawn): <id1>, <id2>` (unchanged) |
| stream `progress` | `Remaining  <stage>[, <stage>…]` or `Remaining  none` (unchanged; the `describe` spelling) |
| stream `deleted` | `Deleted workload '<id>'.` (unchanged) |
| stream ended without `deleted` (clean EOF), exit 0 | `Workload '<id>' is still being deleted. The delete continues on the control plane.` then `Next: overdrive workload describe <id>` |
| `--detach`, outcome `accepted`, `volumes` false | `Accepted the deletion of workload '<id>'.` |
| `--detach`, outcome `accepted`, `volumes` true | `Accepted the deletion of workload '<id>' and the erasure of its volumes.` |
| `--detach`, `already_deleting` | `Workload '<id>' is already being deleted.` (unchanged) |
| `--detach`, `already_deleted` | `Workload '<id>' was already deleted.` (unchanged) |
| `--detach`, after the line above and the optional Routes line | `Endpoint: <endpoint>` then `Next: overdrive workload describe <id>` (unchanged) |

The streaming accepted event carries no outcome, so a streaming delete of an already-deleting or already-deleted id prints the `accepted` text, then its `progress` or `deleted` lines; the three-way wording exists on `--detach` only.

**Code changes that follow (crafter, within this pin; no other public surface changes).**
1. `overdrive-reconcilers/src/workload_lifecycle.rs`: add the module-private schedule table and `teardown_backoff(attempts: u32) -> Duration` (index `attempts - 1`, saturating at the last entry; `attempts` 0 maps to the first). `paced_retry_deadline` calls it instead of `backoff_for_attempt`. `pace_teardown`, `next_teardown_evaluation_at`, `PacedEmission` and the persisted shape are unchanged; `backoff_for_attempt` and `RESTART_BACKOFF_DURATION` keep serving the restart policy. Tests that pin a one-second teardown retry are updated to the schedule (monotone non-decreasing, capped at 60 s, first entry 1 s).
2. `overdrive-cli/src/http_client.rs`: delete `DELETE_STREAM_TIMEOUT` and the `.timeout(DELETE_STREAM_TIMEOUT)` call; the streaming delete is sent through a client with the connect timeout and no total timeout (reuse or generalise the tunnel client's builder; the HTTP/1.1-only restriction is not required by the delete). Rewrite the method doc: the server's `streaming_cap` ends the stream, and the client sets no limit.
3. `overdrive-cli/src/commands/workload.rs`: `delete_streaming` returns `Result<DeleteStreamEnd, CliError>` where `DeleteStreamEnd` is the two-variant enum `Deleted` (the terminal `deleted` event arrived) and `StillDeleting` (the stream ended cleanly without it). The clean-EOF `CliError::Transport { cause: "the stream ended before the workload was deleted" }` is removed; chunk errors stay `Transport`. Update the doc comment accordingly.
4. `overdrive-cli/src/render.rs`: change the `Accepted` stream text and the detached `Accepted` text per the table (drop `volumes_word` from both; keep it for nothing else, delete it if unused); add `workload_delete_still_deleting(workload_id: &str) -> String` rendering the two lines above.
5. `overdrive-cli/src/main.rs`: on `Ok(DeleteStreamEnd::StillDeleting)` print `render::workload_delete_still_deleting(&id)` and exit 0; on `Deleted` print nothing further.
6. Tests asserting the old strings or the 24 h ceiling are updated to the table (acceptance for the rendered text; a stream that ends without `deleted` yields `StillDeleting`, not an error).

**`overdrive workload describe` rendering of `lifecycle` (pinned).** Rendered only by `render::workload_describe` (the one live describe renderer; no second renderer is added) from `out.snapshot.lifecycle`; `out.workload_id` supplies `<id>`. Timestamps are printed verbatim as the wire string (`UnixInstant` canonical `<seconds>.<nanos>`, 9 nanos digits); the CLI adds no calendar formatting. Stage names are the `TeardownStage::as_str` literals, joined by `", "` in the wire's declaration order. The label is followed by two spaces, as the existing `Waiting  ` and `Volume  ` lines are.

| `lifecycle` | Rendered lines (exact; `<…>` is substituted) |
|---|---|
| absent, or `declared` | nothing added: output is byte-identical to today |
| `deleting { requested_at, volumes, remaining }` | first two lines of the output, then the normal kind-aware body unchanged:<br>`Deleting  <id> is being deleted (requested at <requested_at>; volumes: <erase\|keep>)`<br>`Remaining  <stage>[, <stage>…]` — or `Remaining  none` when `remaining` is empty (only completion is left) |
| `deleted { deleted_at }` | exactly one line, and nothing else (no kind header, no table, no sections):<br>`Deleted  <id> was deleted at <deleted_at>` |

`<erase\|keep>` is `erase` when the recorded `volumes` is true, `keep` when false. For both `deleting` and `deleted` the empty-state signpost (`empty_state_message`, "spec committed but not yet converged") is **not** rendered: it is gated on `lifecycle` being absent or `declared`, in addition to its existing `allocations_total == 0` gate. The line `<id> was deleted` and `erasing_volume` appearing in the `Remaining` line are the substrings the user stories (US-WD-1b, US-WD-3, US-WD-5) and `retire-a-workload.yaml` step 3 name; no DISTILL test or journey line asserts any other text today, so this pin adds no conflict. Failures this prevents: a Deleted workload (no rows) printing the "waiting to converge" signpost and reading as a stalled deploy; a Deleting workload with no allocations printing the same signpost; and the CLI, the tests and the 409 `workload_deleting` message (`remaining: <stages>`, same joiner and `none`) spelling the stages differently.

### Other consumers of a Deleting workload (part of DD-9, approved; each prevents a reachable failure)

`tunnel_workload` refuses a Deleting id (409 `workload_deleting`) instead of opening a session into a VM being killed. The public-ingress frontend resolver (`gateway/frontend.rs` `IntentServiceFrontendResolver`) answers `ServiceAbsent` for a workload whose head is not `Declared`, so new connections are refused cleanly during Deleting instead of reaching a purged VIP and, after release, `ServiceVipUnavailable`. Route admission is unchanged (R3 leaves Routes declared; the resolver already answers `ServiceAbsent`). `GET /v1/workloads/:id` still returns the spec while Deleting. Evidence lane (user ruling 3, 2026-12-07): the resolver's `ServiceAbsent` for a head that is not `Declared` is covered by a resolver unit test in `overdrive-gateway`, not by an end-to-end test; the tunnel refusal is covered by the `workload_deleting` refusal acceptance tests.

### Allocation-id scope for every reader

One accessor in `overdrive-core` returns a workload's in-scope `alloc_status` rows. **It is cross-crate public surface** (consumed by `overdrive-reconcilers`, `overdrive-control-plane` and the conformance driver's projection), so its owner, signature and contract are pinned here:

```
// overdrive-core, module aggregate::lineage (beside AllocFloor and WorkloadHead)
pub fn in_scope_alloc_rows<'a>(
    head: &WorkloadHead,
    workload: &WorkloadId,
    rows: impl IntoIterator<Item = &'a AllocStatusRow>,
) -> Vec<&'a AllocStatusRow>
```

Contract. Pure and synchronous: no I/O, no store handle, no clock. Postcondition: the result holds exactly the input rows whose `workload_id` equals `workload` **and** for which `head.alloc_floor.owns(&row.alloc_id)` is true, in input order; it never adds, clones or reorders a row. A row whose allocation id has no parseable attempt index is not owned, so it is out of scope (this is `AllocFloor::owns`'s own edge case, not decided here). Idempotent: filtering the result again returns it unchanged. The accessor takes a head, not an `Option`: **an id with no head has no incarnation, so it has no in-scope rows; it does not mean "all rows".** Each caller decides what an absent head means for it (never-declared: 404 or an empty set) and never passes a made-up head. The caller reads the head once per evaluation and uses that same head for the phase decision and for this call, so the phase and the rows cannot come from two different reads. How a site obtains the head and the rows is that site's internal structure; only this function's name, parameters and contract are pinned. The failure this prevents: a reader that filters `alloc_status_rows()` by workload id alone replays a deleted incarnation's rows (a deploy stream reporting the old terminal `Failed`, an inherited restart budget, a tunnel selecting a dead allocation), or two readers comparing against the floor differently. Every site that selects rows by workload id uses it: WL and `ServiceLifecycle` hydration, the `alloc_status` handler and its `restart_budget_from_rows`, `tunnel_workload`, `tunnel/select.rs`, `streaming.rs` (deploy streams must not replay an old incarnation's terminal rows), `svid_lifecycle` and `vm_reclamation` (terminal-only after completion; they gain the accessor with the rest so no raw workload filter remains). A reader that filters `alloc_status_rows()` by `workload_id` directly is a review rejection. `mint_alloc_id` numbering is `max(in-scope row index + 1, issued-ledger index + 1)` (the existing `next_allocation_attempt` rule, unchanged), and a minted id is never below the floor without the floor being an input of `reconcile`: the issued ledger (`WorkloadLifecycleView.restart_counts`) records every id the reconciler ever minted in the same `next_view` as the mint, nothing prunes it (the View is inert across a deletion, DD-4), and completion raises the floor to one above the greatest index among the workload's rows, every one of which was minted and so is in the ledger; hence `ledger index + 1 >= floor` and the floor never reaches `reconcile`. `WorkloadLifecycleState` gains no field for it: the floor is applied only at hydration, where `hydrate_actual` scopes the rows through `in_scope_alloc_rows` from the one head read.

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

Subsystem `specs/quint/workload-deletion/` (spec `workload_deletion.qnt`, `hazard/deletion_hazards.qnt`, `checks.toml`, `README.md`, recorded `evidence/`; first-round findings in `design/quint-workload-deletion-findings-1.md`). **Result (metal host, kernel 7.0.0-44; re-recorded 2026-12-07 after the final review gate): 17 of 17 checks match their expectation; `verify-evidence` passes.** Safety is TLC-exhaustive on four spec kinds (job, job+volume, service, service+volume; 293,089 distinct states; 95 s wall in the recorded run); `L_DELETE_COMPLETES` holds; the six hazards (DD-1, DD-2, DD-4, DD-5, DD-6, DD-7) each produce their counterexample; the nine named runs hold (all `ci = true`). The review-gate changes to the spec: boot rebuilds listener facts only while the VIP is held (and `F` for every Service body, so "`F` held, no facts, VIP free" is a reachable state and a recorded expect of `crash_at_each_stage_resumes`); the incarnation id is gone (the floor alone, with a model-only `cbase` ghost for `I_FRESH_INCARNATION`); the unreachable `ReclaimRemoveBusy` action is removed (a temporary TLC check showed `rph == RELEASED implies claim == 0`); the act-once `latch` variable is replaced by `faults == FB` in its single hazard instance; the `wd-safety-tlc` budget is `heap_mb = 3072`, `workers = 4`, `timeout_secs = 360` (measured 1.7 GiB peak, 87–95 s). Not modelled: the no-pool `PoolUnavailable` case (covered by the planner property test and `a_node_without_a_volume_pool_never_completes_a_volumes_delete`, below) and the Conflict rollback of a failed create (obligation under "Acquirers"). No counterexample to any decision. The model surfaced three design gaps (boot rebuild of facts and `F`, the acquirer of the addresses, a crash dropping the reclaimer's claim) and three clarifications; each is pinned below ("Pins the model required"). Decisions modeled: DD-1, DD-2, DD-4, DD-5, DD-6, DD-7. Abstraction: one node, one workload id, `NA` allocation indices, one volume; owners: operator (submit, stop, restart, delete), WL (hydrate, launch lane with `Pending → Running`, stop), the volume pool (presence, claim holder, dirty/zero), the allocators, the intent head. Environment actions: control-plane crash with a stray VMM, boot reclamation before any tick, a killed `lvremove` leaving a present-inactive volume, a failing allocator write. Fairness only on Overdrive's own actions (ticks, boot, executors). Named critical scenarios (one named run each): `delete_volume_less_job`, `delete_service_with_volume`, `delete_during_launch_supersedes`, `crash_at_each_stage_resumes`, `redeploy_refused_then_fresh`, `release_failure_retried_until_free`, `stop_racing_delete_conflicts`, `present_inactive_volume_reclaimed`, `volume_held_by_draining_vmm_waits`. Invariants: `I_COMPLETE_LAST`, `I_NO_LEAK` (an extent is released only after a zero pass under the claim with no later write), `I_ZERO_ONLY_WITHOUT_LIVE_ALLOC`, `I_REDEPLOY_REFUSED`, `I_FRESH_INCARNATION`, `I_NO_STRAY_STOP`, `I_ADDRESSES_FREE_AT_COMPLETE`; liveness `L_DELETE_COMPLETES`. One hazard variant per decision (DD-1 declaration removed at the delete commit, DD-2 unguarded transitions, DD-4 no floor, DD-5 completion not last, DD-6 act-once release latch, DD-7 reclaim without the claim and live-allocation gate).

**Ending an allocation is one modelled step (user-approved 2026-12-17, decision "allocation end, option a").** The action `WlEnd` moves a row `Running → Ended` in one step: the VMM is killed and the volume claim lingers until the environment action `Drain` releases it. There is no `WorkerEnd` action and no `R_DRAIN` row state in the model, and `Draining` is not a modelled step. This matches production, where the observed row stays `Running` while `driver.stop` runs and then becomes `Terminated`; nothing writes `Draining` (G-8). Evidence: `docs/research/orchestration/allocation-stopping-state-comprehensive-research.md` (Nomad and Kubernetes keep the observed state running until the workload ends; "stopping" is intent-side). Conformance mapping: `WlEnd` is driven through the Deleting branch's `StopAllocation` for the `Running` row, run by the reconciler, and the driver waits for the row to read `Terminated` or `Failed` through the `row` accessor below; `Drain` maps to the same `SimVolumeBacking` environment hook that releases the claim.

Pinned conformance projection (testing.md § Quint conformance; design.md § "Pin the observable projection"): the production owner is `WorkloadLifecycle` composed through `run_server` handlers and `ReconcilerRuntime` (as `quint_node_volume.rs`), actions map to driving ports (submit/delete/stop/restart handlers; `SimVolumeBacking` environment hooks; boot via `boot_serve`). The `Acquire` action no longer exists: `CreateCommit` is the `POST /v1/workloads` call and its projection shows VIP, `F` and facts held for a Service. The README of the spec carries the same table.

| Spec variable | Owner accessor (the conformance driver reads only this) |
|---|---|
| `ph`, `floor`, `spec`, `dreq` | `IntentStore::get(IntentKey::for_workload_head(&id))` decoded to `WorkloadHead` (`ph` from `phase`; **`floor = head.alloc_floor + 1`**: production allocation indices are 0-based (`AllocationId::attempt_index`) while the model's are 1-based, and the model initialises `floor = 1` (user-approved 2026-12-17, decision "floor projection base, option a")); `spec` and `dreq` by the two-hop read pinned under "Revision identity": head → `DeletionRequested.declared` → Declared revision's intent for `spec`, the `DeletionRequested` row for `dreq` (for a `Declared` head, `head.revision` is the Declared revision and `dreq` is false) |
| `body`, `stopF` | `IntentStore::get(IntentKey::for_workload(&id))` / `IntentKey::for_workload_stop(&id)` is `Some` |
| `row` | `ObservationStore::alloc_status_rows()` filtered by the in-scope row accessor (§ "Allocation-id scope for every reader") |
| `vol` | `VolumeFacts::presence(&id)` |
| `claim` | `VolumeBacking::claim_state`; `SimVolumeBacking` is the named arbiter of the kernel claim holder, paired Tier-3 S-VOL-T3-04 (existing) |
| `vip` | `ServiceVipView::assigned_vip(digest)`, digest = `spec_digest` of the declared revision's intent; owner `PersistentServiceVipAllocator` (the real type in every composition) |
| `fr` | `FrontendAddrView::frontend_of(&MeshServiceName(<id>.svc…))`; owner `FrontendAddrAllocator` (the real type) |
| `facts` | `ListenerFacts::fact_for(&ServiceId)` for the workload's listeners; owner `ListenerFactStore` (the real type) |
| `backends` | `ObservationStore::service_backends_rows(&ServiceId)`: true iff a row exists with at least one backend |
| `prog` | `ProgrammedServiceView::programmed_fingerprint(frontend)` is `Some`; `SimDataplane` is the named arbiter of the dataplane's programmed state, paired Tier-3 `overdrive-dataplane/tests/integration/programmed_service_view_equivalence.rs` (existing) |

Model-only (the driver does not project them): `alive` (a VMM process is running; its observable counterpart is `VmHostState::observe().scopes[alloc].pids`, read by the Tier-1 composed oracles, not by `from_driver`), `dirty` (the Tier-3 read-back is its counterpart), `leaked`, `stray`, `redeploy`, `cbase`, `creates`, `lp`, `hp`, `hpArg`, `hv`, `supDue`, `nxt`, `down`, `faults`, `rph`. Each is annotated `// model-only` in the spec. How the driver obtains the instance behind each accessor (the `Arc` the composition built) is test support, DISTILL's to shape (see "Test support" below); the constraint is that it is the instance the composition root passed to `HydrationContext`, never a second one.

### Pins the model required

- **Boot rebuild.** `ListenerFactStore::rebuild_from_intent` and `rebuild_frontend_addrs_from_intent` scan `workloads/*` bodies; the body persists through Deleting (ADR-0381), so both rebuild a Deleting Service unchanged (facts only while the VIP is still held, `listener_facts.rs:278-284`; `F` for every Service body, `boot_rebuild.rs:122-154`). So after the VIP is released a crash and boot leaves `F` held with no listener facts, and the planner must read `F` itself (`FrontendAddrView`), not infer it from the facts; the `ReleaseServiceFrontend` stage is satisfied only when both are gone. This is why `FrontendAddrView` stays and the model keeps eviction of facts and release of `F` as separate steps (`TickEvict`, `TickRelF`); the executor still does both in one idempotent action. Obligation: a seeded-sim test that restarts `serve` between the delete commit and the purge and between the purge and the releases (assumption A7).
- **Acquirers.** The only acquirer of the VIP, `F` and listener facts is `submit_workload`. Pinned order (the code's order today, kept): read head and body, **decide** (refuse on Deleting, `Unchanged` on identical bytes, conflict on different bytes, create otherwise) **before any allocation**; on a create path, assign `F`, then allocate the VIP (both **before** the guarded create transaction, so an exhausted `F` block or a failed VIP write fails the submit before anything commits, as `handlers.rs` §4a/§4b do today); commit the guarded create transaction; upsert the listener facts **after** the commit (they need the VIP and are in memory; a crash between the commit and the upsert is repaired by boot rebuild, A7). On `Conflict` the handler re-reads the head and re-decides, and the rollback follows the re-read head (declared spec by the two-hop read; "this call's digest" is `spec_digest` of the intent this call submitted):

| Re-read head | Outcome | Releases this call's VIP | Releases `F` |
|---|---|---|---|
| absent or `Deleted` | nothing owns the id: the create is retried or refused with 409 `conflict` | **yes**, as the last holder of the digest (holder rule below) | **yes**, as the last holder of the id (holder rule below) |
| `Declared` or `Deleting`, naming **a different digest** | different-spec conflict (409 `conflict`) or refusal (409 `workload_deleting`) | **yes**, as the last holder of the digest (this call's digest differs from the owner's, so no committed owner holds the entry) | **no** |
| `Declared` or `Deleting`, naming **the same digest** | `Unchanged` (a racing identical create won) or refusal (409 `workload_deleting`) | **never** (identical bytes mean the same digest, so the VIP entry is the live owner's) | **no** |

`F` is keyed by the workload id, so releasing it while a `Declared` or `Deleting` head owns the id would evict the live `F` (the corruption `handlers.rs` ASSIGN-02 forbids); the VIP is keyed by digest, and a digest includes the workload id, so two identical submits share one entry. This replaces today's "release the VIP on every conflict path" only for the same-digest row (today's `handlers.rs:607-615` releases on a different-spec conflict, where it is correct). The failure each rule prevents: a leaked durable VIP with no workload to release it (rows 1 and 2); an evicted live `F` (rows 2 and 3); and, in row 3, the freed VIP of a live owner: two identical submits race, the first commits, a delete moves the head to `Deleting`, the second's `Conflict` re-reads a `Deleting` head of the same digest and is refused; releasing "this call's VIP" would free the digest the `Deleting` workload still holds, and `ReleasingAddresses` would then read the VIP as already free while the dataplane purge still needs it (G-4). **Outside the model:** the Quint abstraction (`CreateCommit`) does not contain the pre-commit allocation or the rollback, so no model check covers this rule. Obligation (a seeded `overdrive-sim` test, DISTILL's): two identical submits, a delete between them, then the second submit's conflict and refusal; assert the VIP of the digest is still held until the delete's `ReleasingAddresses` stage releases it, and that a different-spec conflict still releases only its own VIP. `WorkloadLifecycle`, `ServiceLifecycle` and the hydrator only read `assigned_vip` (it returns `None` rather than allocating). So no acquisition can follow a release: a create path is reached only from a head that is absent or `Deleted`, and every other phase is refused at the read. **The Quint model abstracts the pre-commit allocation, the post-commit facts upsert and the rollback into `CreateCommit`** (a Service create commits holding VIP, `F` and facts; the spec has no separate `Acquire` step). The window in which addresses are held for a create not yet committed is not modelled; the deletion protocol does not read it, and the leak it could produce (a crash between the allocation and the commit) is the existing behaviour of `submit_workload`, unchanged by this design.

  **Holder rule (2026-12-08; a detail within DD-2 and DD-6).** The table says what a rollback may release for a re-read head. It does not say who else holds the entry. Two creates of one new id that are in flight together share `F` (`assign` is idempotent per id) and, when their bytes are identical, one VIP entry (`allocate` is a memo hit per digest). Neither the head nor either allocator records that sharing. If the first fails (a hard `store.txn` error, a failed `first_declaration`, a failed VIP write) and its rollback re-reads an absent head because the second has not committed yet, it frees the entries the second still holds. The second then commits a Declared Service with no VIP and no `F` until the next boot rebuild: `describe` answers 500 `ServiceVipMissing` and the dataplane and DNS have nothing for it. The same shape exists on the `Create` and `Deleted` arms of the Conflict re-decide. A create call is therefore a **holder** of what it acquired:
  1. A call registers as a holder, keyed by (workload id, its digest), **before** it assigns `F` and before it allocates the VIP, and stays registered until it settles. It settles in exactly one of three ways: *committed* (the head now owns the entries: unregister, release nothing); *rolled back* (rule 2); *dropped without settling* (the request future is cancelled, for example a client disconnect: unregister, release nothing). A dropped holder never prevents another holder's release.
  2. A rollback releases only as the **last holder**. The VIP entry (rows 1 and 2) is released only when no other registered holder has the same digest. `F` (row 1) is released only when no other registered holder has the same workload id. A holder that is not last releases nothing for that entry; the last of the remaining holders decides from the head it re-reads, by the table. Creates of one new id with different bytes share `F` and no VIP entry: the loser frees its own VIP entry and leaves `F`.
  3. Registration together with the acquisitions that follow it, and a rollback's unregister, last-holder test, head re-read and release, are mutually exclusive within the process. No create can register between a rollback's last-holder test and its release. The exclusion is **not** held across the guarded commit, so creates still overlap at the commit and `Require(head == head_bytes)` stays the only guard of the head. ADR-0382 is unchanged; this is not a per-workload mutex over transitions. Lock order is the exclusion first, then the VIP allocator; nothing takes them the other way.
  4. The holder state is in-process and is never persisted. It covers holders in this process only; cross-node consistency of the allocators is #388. No wire, port, persisted or public surface is added or changed: `FrontendAddrAllocator`, `PersistentServiceVipAllocator`, `ServiceVipView`, `FrontendAddrView` and their `Sim*` adapters keep their contracts, and the deletion stages release by their own path (the allocator state, ADR-0386), not through the holders.
  5. A call that decides `Unchanged`, `Conflict`, `Deleting` or `Deleted` at its first read acquires nothing and never registers.

  Remaining exposure (unchanged from the pin above, not widened): when a rollback's own head re-read fails, or a holder is dropped without settling, its entries are not released. A durable VIP entry then stays until the same bytes are submitted again (the memo is reused), and `F` until the next boot; #211 has no orphan sweep. The bound is one VIP entry per distinct failed spec. **Outside the model:** the holder rule lives in the pre-commit window the Quint abstraction (`CreateCommit`) omits, so no spec change is made. Obligation (DISTILL's, a fixed-schedule `overdrive-sim` test beside `acquirers_rollback.rs`; the fault device for a hard commit error is test support, DISTILL's to shape): (a) two identical submits of a new Service id, the first parked before its commit and then failed with a hard error, the second committing; after both return, the VIP and `F` are held and `describe` is 200; (b) the same with different bytes: the loser's VIP entry is free, the winner's VIP entry and `F` are held.
- **Claim on crash.** A reclaimer's exclusive claim is an fd; process exit closes it (`kernel/exit.c:971 @ v7.0`, `exit_files`), so a crash never leaves the claim held by Overdrive (assumption A8).
- **Completion re-checks only the head.** Correct because nothing re-acquires while Deleting and each stage is re-decided each tick before `CompleteWorkloadDeletion` is emitted; the executor's head check (phase is `Deleting`, then `Require` on the bytes read) makes a repeated or late action a no-op.
- **Overlapping reclaim calls.** The kernel claim is the guard: a second `reclaim` while one runs gets `Held` with no zeroing and no removal; the lane already awaits one dispatch before the next hydration.
- **Stage applicability.** `ErasingVolume` applies iff `request.volumes` and the declared spec declares a volume; it emits `ReclaimWorkloadVolume` while `presence == Present` and is satisfied when `Absent` or not applicable.

### Boundary scenarios the model does not encode, and their named tests

| design.md boundary scenario | Why the model has no run | Named evidence |
|---|---|---|
| Late success cannot resurrect or overwrite a newer terminal state | One atomic action per step: a completion that lands after the head left `Deleting` is a stutter by construction; the executor's phase check and `Require` are the production counterpart | `a_repeat_delete_after_completion_reports_already_deleted` (`workload_deletion/delete_a_workload.rs`) covers the handler on a `Deleted` head. `completion_executor_late_success.rs` (`overdrive-control-plane` acceptance) covers the completion executor on a `Deleted`, a `Declared` and an absent head: no write, `Ok` |
| Feature disabled / node without a volume pool: `PoolUnavailable` never reports `Absent` and the delete never completes | The model's pool is always composed, so `vol` is always observable | `a_node_without_a_volume_pool_never_completes_a_volumes_delete` (`workload_deletion/erase_volumes.rs`), the `NoVolumePool` cases of `sim_volume_backing_contract.rs`, and the planner property test (stage never satisfied under `PoolUnavailable`) |

## `[REF]` Assumptions and validation items

Contract-shaping items: **none open** (none has a falsification that changes a contract; see classification). Spikes run by this DESIGN: none new — the kernel facts are read in source (above), and the pool facts the design uses (`lvremove` on present-active and present-inactive volumes, the `O_EXCL` claim, a killed removal) are proven facts of the volume feature's spike V-1 (`docs/feature/node-local-persistent-volume/spike/findings.md`).

| ID | Assumption or item | Class | Discharged by |
|---|---|---|---|
| A1 | A second exclusive open of the dm node gets `EBUSY` while the first fd is open | proven fact | `block/fops.c:656-659,682-683`, `bdev.c:563-573,608-610 @ v7.0`; spike B2b |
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

Validation budget (design.md): the Quint subsystem is 17 checks, all `ci = true`, about 3 minutes serial (safety 95 s at 4 workers and a 3072 MiB heap, per `checks.toml`; the others 3 to 21 s each); growth beyond it needs the user's approval. No new lane, xtask command or test tier is added.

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

---

# Wave: DISTILL (Quinn, 2026-12-07)

> Status: authored; re-aligned to the DESIGN pins of 2026-12-07 and revised after the final review gate round 1 (user rulings 1 to 4: `ServerHandle::hydration_read_ports()` approved test support; Tier-3 `bpftool` evidence for K2 declined; the gateway's `ServiceAbsent` covered by a resolver unit test; US-WD-1 split into US-WD-1a and US-WD-1b). Specification is this section; the executable tests are Rust (no `.feature` files, `testing.md`). RED proof per test: `distill/red-classification.md`. Reconciliation passed: 0 contradictions between DISCUSS and DESIGN beyond the accepted "Changed assumptions". No DEVOPS wave: project defaults used (warning). Verification on metal after the revision: workspace `check --all-targets --features integration-tests` green; `conformance-lint`, `placement-lint` clean; clippy `-D warnings` and rustfmt clean on the touched crates; `overdrive-control-plane` `-E 'test(workload_deletion) or test(quint_wd) or test(completion_executor_late_success)'` 73 of 73 (every pending test passes because its `should_panic` matched its own stated RED; guards pass); core, store-local, sim, host, cli and gateway with `--features integration-tests` 2093 of 2093. Nothing is committed.

## `[REF]` Walking-skeleton strategy and test placement

Strategy B per the DISCUSS record: real `run_server` composition, `Sim*` adapters only at port boundaries, driven through the pinned HTTPS surface (`DELETE /v1/workloads/:id?volumes=`, `GET /v1/allocs?job=`), never the `overdrive` binary. The walking skeleton is `a_running_job_is_deleted_and_reported_deleted_while_a_neighbouring_service_is_untouched` (`tests/integration/workload_deletion/delete_a_workload.rs`): Running Job deleted, Deleting observable, Deleted reported, neighbour untouched (universe equality). Placement: shape-A tests `#[overdrive_test(guest = "cgroup-default")]` + `#[tokio::test]`; Tier-3 volume tests `guest = "cgroup-default", profile = "volume-pool"`; pure/Sim/core/store/CLI/quint tests `host_pure` (entrypoint default or `placement!`). No `native_launcher`. All wire bodies are decoded as `serde_json::Value` against the pinned field names because the wire types are not pinned as Rust types.

## `[REF]` Test inventory (per slice and tier)

Contract shapes: P pure, B bounded-change, U unbounded-preservation. R = pending, proven RED by a `#[should_panic]` naming the failing assertion (control-plane tests: the test's own name in the string); G = guard (passes today). Slices: 01a (head, revisions, guarded transitions, visible through describe and the existing submit/stop refusals) and 01b (the delete verb, its stream, describe-after-delete) replace the former slice 01.

| Pkg | File (under `crates/…`) | Tests | Slice / story | Tier | Shape | R / G |
|---|---|---|---|---|---|---|
| T1 | `overdrive-core/tests/acceptance/workload_lineage_contract.rs` | `AllocFloor` owns/raised_above/idempotence, `attempt_index`, head and revision keys, structural `is_lineage_key`; envelope roundtrip proptests; phase labels; canonical classifier; `in_scope_alloc_rows_returns_exactly_the_workloads_rows_the_floor_owns` (proptest over arbitrary row sets, attempt indexes, unparseable ids and floors: exactly the workload's owned rows, in input order, same rows, idempotent; added at user approval 2026-12-07) | 01a, 02 (DD-1, DD-4) | 1 | P | 10 R / 4 G |
| T1 | `overdrive-core/tests/schema_evolution/workload_head.rs`, `workload_revision.rs` | golden `FIXTURE_V1` for the head in each phase (Declared, Deleting, Deleted) and the revision in each body variant | 01a | 1 | P | 5 G |
| T1 | `overdrive-store-local/tests/acceptance/txn_require.rs` | `Require` commit, conflict writes nothing and emits no watch event, `expected: None`, pre-batch visibility, N racing transitions → exactly one commits | 01a (DD-2, G-1) | 1 | B | 9 R / 1 G |
| T2a | `overdrive-control-plane/tests/integration/workload_deletion/{delete_a_workload,delete_stream,deleting_refusals,head_transitions}.rs` | walking skeleton, stopped delete + audit revision, retention bound, unknown id, repeat while Deleting/after completion, NDJSON stream, disconnect does not cancel, head-transition table (one per row), stop-or-restart racing delete (one test over both verbs), refusals on Deleting/Deleted, describe/alloc-status lifecycle; the guard that `DELETE` is answered 405 today | 01a (lifecycle, head rows), 01b (delete, stream, refusals) | 1 | B/U/P | 17 R / 6 G |
| T2a | `…/workload_deletion/acquirers_rollback.rs` | two identical submits, a delete, a conflict then a refusal never free the Deleting workload's VIP or `F`; a conflict of another spec frees only its own VIP; holder rule: a create whose guarded commit fails hard never frees the VIP or `F` of an identical create still in flight (VIP, `F`, `describe` 200, dataplane and DNS), and with different bytes frees only its own VIP and leaves `F` (fault device: `AllocatorFaultStore::park_next_guarded_commits` / `fail_parked_commit`) | 01a/01b (the Acquirers rollback, ADR-0382/0386; holder rule, DD-2/DD-6) | 1 | U/B | 4 R |
| T2a | `…/workload_deletion/reuse_the_id.rs` | fresh declare, new revision for identical bytes, generation and floor advance, floor-scoped allocation, no observation row deleted, no old crash facts, budget not inherited, redeploy during Deleting refused | 02 (US-WD-2) | 1 | B/U | 6 R |
| T2a | `overdrive-control-plane/tests/acceptance/completion_executor_late_success.rs` | the completion executor on a `Deleted`, a `Declared` and an absent head: `Ok`, no key changes | 01b (boundary scenario "late success") | 1 | B | 3 R |
| T2b | `…/stop_serving_a_deleted_service.rs` | TCP and UDP dataplane/NXDOMAIN/no healthy row; release only after purge (ordering oracle); Route reported and left declared; stop/restart keep VIP, `F`, facts (D3) | 04 (US-WD-4) | 1 | B | 4 R / 1 G |
| T2b | `overdrive-gateway/src/frontend.rs` (unit) | a Service whose head is `Deleting` or `Deleted` resolves `ServiceAbsent` while its body and VIP stand; a `Declared` head resolves (user ruling 3) | 04 (US-WD-4) | 1 | U | 1 R |
| T2b | `…/workload_deletion/return_the_service_addresses.rs` | both addresses free; failed allocator delete retried, paced; same-spec redeploy then second delete releases again | 05 (US-WD-5) | 1 | B | 3 R |
| T2b | `…/workload_deletion/delete_at_any_moment.rs` | in-flight launch superseded; crash-looping Service; waits for the worker; boot reclamation before first tick | 06 (US-WD-6) | 1 | B | 4 R |
| T2b | `…/workload_deletion/deletion_invariants.rs` | crash at each stage of a Service delete (honest state checked at every observation), D13 three-workload universe at every tick | 01b–06 (K1, K2, K4, D13) | 1 | U | 2 R |
| T2b | `overdrive-cli/tests/acceptance/workload_delete_cli_surface.rs` | `workload delete <id> --volumes --detach` parses | 01b | 1 | P | 1 R |
| T2b | `overdrive-cli/tests/acceptance/workload_describe_lifecycle.rs` | `describe_renders_the_declared_deleting_and_deleted_lifecycle_exactly`: through `WorkloadDescribeOutput`, `declared` byte-identical to today, `deleting` as two lines (`volumes: erase\|keep`, `Remaining  none` when empty) then the unchanged body, `deleted` as exactly one line, signpost suppressed for both (added at user approval 2026-12-07) | 02-08 (US-WD-1a, 1b, 3, 5) | 1 | P | 1 R |
| T3a | `overdrive-sim/tests/acceptance/sim_volume_backing_contract.rs` | `presence` and `reclaim` contract (absent, inactive, Held, failing step, crash restart, idempotent, one-volume universe) + `NoVolumePool` | 03 (DD-7) | 1–2 | B | 11 R / 1 G |
| T3a | `overdrive-host/tests/integration/volume_pool_reclaim.rs` | whole-device zero (K5 read-back on reused extents), present-inactive, `Held`, kill mid-zero, busy `lvremove`, universe diff = one LV, absent, `presence` from `lvs`, failing `lvs`, Sim↔real pairing | 03 (K5, A1–A3, A8) | 3 | B | 9 R |
| T3b | `…/workload_deletion/erase_volumes.rs` | refusal without flag (K6), flag no-op, erase with E1 ordering, never another workload's volume, E3 incl. crash race, delete during claim wait, held claim retried with pacing, request survives restart, no pool never completes; guards: stop/restart/identical redeploy keep volume; data-dir restart erases nothing (R5). Runs on the production `VmDriver` over a `SimVmm` | 03, 06 | 1 | B/U | 11 R / 4 G |
| T4 | `overdrive-control-plane/src/quint_workload_deletion.rs` | 9 `#[quint_test]` + 1 `#[quint_run]`, each labelled with its run | all | 1 | B | 10 R |

Deleted in this revision (review): the six serve-restart one-point tests (covered by `crash_at_each_stage_resumes` and the Service crash test); the Job variants of the seeded honest-state and crash tests; the hand-rolled seeded schedule explorers (the conformance driver's `Safety` comparison replaces them; a K4 oracle inside the driver was not needed because the per-step state comparison against the spec already asserts `I_COMPLETE_LAST`, `I_ADDRESSES_FREE_AT_COMPLETE`, `I_NO_LEAK` at every step); the refusal-while-erasing duplicate, the pool-command-retry duplicate and the present-inactive test of `erase_volumes.rs`; the clap-behaviour tests of the CLI surface.

Journey `failure_modes` coverage: never-declared id, repeat delete, delete without flag, redeploy during Deleting, stuck erase (no pool, held claim), serve restart mid-delete, failed release, launch race: each has a named test above.

## `[REF]` Adapter coverage

| Driven adapter / port | Real-I/O or real-adapter test | Sim-port tests |
|---|---|---|
| `IntentStore` (`LocalIntentStore`, `Require`) | `txn_require.rs` (real redb) and every `workload_deletion` test (real `LocalIntentStore` under `run_server`) | allocator-delete fault wrapper and guarded-commit park at the store port (`AllocatorFaultStore`) |
| `VolumeBacking` / `VolumeFacts` (`LvmVolumeBacking`) | `volume_pool_reclaim.rs` (real LVM, native metal guest, `volume-pool` profile) | `SimVolumeBacking` contract; `erase_volumes.rs` over the production `VmDriver` on a `SimVmm` |
| `ObservationStore` | real `LocalObservationStore` under `run_server` | none (never deleted; D15 asserted) |
| Dataplane (`SERVICE_MAP`/Maglev/`REVERSE_NAT`) | **Tier 1 plus the finalize EDD capture only** (user ruling 2, 2026-12-07; recorded in Changed assumptions): the purge path is unchanged existing code and `programmed_service_view_equivalence.rs` checks `SimDataplane` against the real adapter | `SimDataplane` in `stop_serving_a_deleted_service.rs` and as the named arbiter of `prog` in the conformance driver |
| `FrontendAddrView` / `F` | none (an in-memory allocator; no real I/O) | read through `ServerHandle::hydration_read_ports` (the `AppState` instance) in Tier 1 and the conformance driver |
| Operator route (`DELETE /v1/workloads/:id`) | real HTTPS server in-process | n/a |
| Public-ingress frontend resolver | real `LocalIntentStore` in the resolver unit test | `SimServiceVipView` |

## `[REF]` Scaffolds (T0; all `// SCAFFOLD: true`, body panics `RED scaffold: …`)

| Scaffold | File | Pinned by |
|---|---|---|
| `aggregate::lineage` types (real) with panic fns `AllocFloor::owns`, `raised_above` and the pinned `in_scope_alloc_rows(head, workload, rows)`; envelopes `WorkloadHead*`, `WorkloadRevision*` (real, V1); the head is `{generation, revision, phase, alloc_floor}` (the `Incarnation` type is gone; no incarnation id exists) | `overdrive-core/src/aggregate/lineage.rs` | Interface contracts § Lineage types, ADR-0048 |
| `IntentKey::{for_workload_head, for_workload_revision, workload_revision_prefix}` and the associated fn `IntentKey::is_lineage_key(key: &[u8]) -> bool` (raw stored key bytes; the earlier `&self` scaffold is replaced) | `aggregate/mod.rs` | Lineage types |
| `AllocationId::attempt_index` | `id.rs` | Lineage types |
| `TxnOp::Require` (+ panic arms in `redb_backend.rs`, action_shim fake store, two test matches) | `traits/intent_store.rs` | Behavior contract |
| `Action::{ReleaseServiceFrontend, ReclaimWorkloadVolume, CompleteWorkloadDeletion}`, each `{ workload_id, correlation }` (no `deletion` field) (+ dispatch arm) | `reconcilers/mod.rs`, `action_shim/mod.rs` | Actions |
| `VolumePresence`, `VolumeFacts`, `VolumeBacking::reclaim`, `Held`, `VolumeOperation::{Zero,Remove}`; `presence`/`reclaim` panic on `SimVolumeBacking`, `LvmVolumeBacking`; `NoVolumePool` real | `traits/volume_backing.rs`, `volume.rs`, sim and host adapters | VolumeBacking additions |
| `FrontendAddrView` (+ real impl on `FrontendAddrAllocator`) | `reconcilers/hydration.rs`, `frontend_addr_allocator.rs` | Hydration ports |
| `BootAdapters.volume_pool: Arc<dyn VolumePoolProbe>`, moved from `VmAdapters` (single cut; `probe_volume_backing` probes it silently and `boot_server` announces the result, delivering the one composed pool to `AppState.volume_backing`, from which `build_hydration_context` lends `HydrationContext.volumes` and the `ReclaimWorkloadVolume` executor reads the same field) | `node_adapters.rs`, `lib.rs`, `shared_network_test_ports.rs`, `overdrive-cli/tests/integration/serve_fixture.rs` | Composition of the volume pool |

Test support added by this DISTILL (DISTILL's to shape per "Test support"; none is production behaviour and none is pinned): `ServerHandle::hydration_read_ports` (`#[doc(hidden)]`, `cfg(any(test, feature = "integration-tests"))`) returns `HydrationReadPorts`, read-only clones of the instances `AppState` holds and `build_hydration_context` lends to hydration (`ServiceVipView` over the allocator, `ListenerFacts` over the fact store, `ProgrammedServiceView` over the dataplane's read port, `FrontendAddrView` over the one `frontend_addr_allocator`). **Approved by the user (ruling 1, 2026-12-07)** as test support; it is recorded in the DESIGN approval section and is not production surface. `TestDataplaneComposer::with_dataplane` hands the same `SimDataplane` to every boot of a node (the maps a restart finds again). The `FrontendAddrView` and `VolumeFacts` fields of `HydrationContext` do not exist until DELIVER; the pin that DELIVER passes the same `AppState` `frontend_addr_allocator` and the pool composed from `BootAdapters.volume_pool` (never a second instance) is what keeps these reads honest. In the test harness (`support.rs`): `AllocatorFaultStore::park_next_guarded_commit` (a guarded `txn` held at the intent-store port, the same device the conformance driver uses) and `VmMachine` (the simulated machine the production `VmDriver` launches on: a held `Vmm::terminate`, a parked `Vmm::create`, a VMM crash). Step gate on SimVolumeBacking — user-approved test support, 2026-12-07 (H1 option a): `SimVolumeBacking::{step_reclaim, reclaim_parked_at, release_reclaim_phase, ungate_reclaim}` and `ReclaimPhase` (`overdrive-sim`; default no gate; no port method or production type changes); its `park_after` helper is a scaffold until DELIVER writes the `reclaim` body that calls it.

Mechanical side effects of the scaffolds: workspace `rkyv` gains `bytes-1`; `ContentHash` gains rkyv derives; `api/openapi.yaml` lists `zero`/`remove` on `VolumeOperation`. Review F8, traced to the interface contract: the `bytes-1` feature is the one `Declared { intent: Bytes }` needs to be rkyv-archived (the pinned `WorkloadRevisionBody::Declared` of § "Lineage types", rkyv-persisted in a `VersionedEnvelope`), and the `ContentHash` derives are what `WorkloadHead { revision: ContentHash }` and `DeletionRequested { declared: ContentHash }` need for the same persistence. Neither is a line of the contract by name: the derives are a trait implementation on an existing public type (not a new method, type, variant or parameter), and the feature flag a dependency setting. They are flagged here for the DELIVER reviewer to confirm against ADR-0381/0048; if rejected, the alternative is archiving the hash as `[u8; 32]` inside the lineage types, which changes the pinned field types and so goes back to DESIGN. Not scaffolded because the shape is not pinned: `HydrationContext` fields, API wire types, handlers and route, CLI variant, `ApiClient` methods, `plan_teardown`/`DeletionFacts`, the in-scope alloc-row accessor.

## `[REF]` Conformance-driver checklist (`quint_workload_deletion.rs`, testing.md § per-driver checklist)

1. Gate: `placement!(host_pure)`, registered in `lib.rs` under `cfg(all(test, feature = "integration-tests"))`; no always-false cfg. Yes (`conformance-lint` clean).
2. Struct `WdDriver` holds the production composition (real `run_server_with_obs_and_driver` over the real `VmDriver` on a `SimVmm`, pool supplied through `BootAdapters.volume_pool` as a `SimVolumePoolProbe`). Yes.
3. `switch!` maps every action of the spec's `step` (`Init` and every step action; `Acquire`, `ReclaimRemoveBusy` and `WorkerEnd` are gone, and `WlEnd` is the one-step allocation end), no `_` arm. Handlers call the HTTPS routes or the Node/Sim hooks; `DeleteCommit` and `DeleteSupersede` are one `DELETE` call with a post-commit hold at the intent-store port. Every handler checks its guard in production and advances at least one injected tick before it succeeds (review F1): the four that used always-true conditions (`HydratorProgram`, `HydratorPurge`, `TickEvict`, `ReclaimBegin`) now wait on an observable the step moves (the dataplane programs or purges the frontend, the listener facts are gone) or, for the reclaim steps, release exactly one phase of the Sim's step gated `reclaim` (G-6) and wait for the park after the next phase. `GuestWrite` has no production port (a guest fact, model-only `dirty`): it checks its guard against the claim arbiter and fails `not enabled: GuestWrite` when the claim is not held (review F6). Yes, with those documented exceptions.
4. `from_driver` reads every non-model-only variable through the pinned accessor: `ph`/`floor` from `IntentStore::get(for_workload_head)` (decoded `WorkloadHead`: `phase`, `alloc_floor`, with `floor = alloc_floor + 1` for the model's 1-based indices; no incarnation id exists); the declared digest from the named revision (the two-hop read); `body`/`stopF` from `IntentStore::get`; `row` from `alloc_status_rows`; `vol` from `VolumeFacts::presence`; `claim` from `claim_state`; `vip` from `ServiceVipView::assigned_vip`; `fr` from `FrontendAddrView::frontend_of` (read independently of the VIP, so the reachable state "`F` held, no listener facts, VIP free" projects as the spec says); `facts` from `ListenerFacts::fact_for`; `backends` from `service_backends_rows`; `prog` from `ProgrammedServiceView::programmed_fingerprint`. Yes. The projection is labelled with its run so a failure names the run (review F5).
5. Sim reads are the two named arbiters, each marked `sim-arbiter-ok` and paired with a Tier-3 test: `claim` (S-VOL-T3-04) and `prog` while `serve` is down (`programmed_service_view_equivalence.rs`; while up it reads the composition's own port). No driver-maintained map, counter or literal is read, except that `fr` and `facts` project absent while `serve` is down (their owners are in-memory and do not exist, the spec's `CpCrash`). Yes.
6. Nine `#[quint_test]` (one per named run) + `#[quint_run]` seed 1, spec referenced in place. Yes.
7. Target is a stateful module (`step` relation); no `quint` CLI spawned. Yes.

| Test | Spec run | Invariants |
|---|---|---|
| `quint_wd_delete_volume_less_job` | `delete_volume_less_job` | I_COMPLETE_LAST, I_NO_STRAY_STOP, I_FRESH_INCARNATION |
| `quint_wd_delete_service_with_volume` | `delete_service_with_volume` | I_COMPLETE_LAST, I_ADDRESSES_FREE_AT_COMPLETE, I_NO_LEAK, I_ZERO_ONLY_WITHOUT_LIVE_ALLOC |
| `quint_wd_delete_during_launch_supersedes` | `delete_during_launch_supersedes` | I_ZERO_ONLY_WITHOUT_LIVE_ALLOC, I_NO_LEAK |
| `quint_wd_crash_at_each_stage_resumes` | `crash_at_each_stage_resumes` | I_COMPLETE_LAST, I_ADDRESSES_FREE_AT_COMPLETE, I_NO_LEAK, L_DELETE_COMPLETES (resume) |
| `quint_wd_redeploy_refused_then_fresh` | `redeploy_refused_then_fresh` | I_REDEPLOY_REFUSED, I_FRESH_INCARNATION |
| `quint_wd_release_failure_retried_until_free` | `release_failure_retried_until_free` | I_ADDRESSES_FREE_AT_COMPLETE, I_COMPLETE_LAST |
| `quint_wd_stop_racing_delete_conflicts` | `stop_racing_delete_conflicts` | I_NO_STRAY_STOP |
| `quint_wd_present_inactive_volume_reclaimed` | `present_inactive_volume_reclaimed` | I_NO_LEAK, I_COMPLETE_LAST |
| `quint_wd_volume_held_by_draining_vmm_waits` | `volume_held_by_draining_vmm_waits` | I_NO_LEAK, I_ZERO_ONLY_WITHOUT_LIVE_ALLOC |
| `quint_wd_randomized` | random traces | Safety |

All ten stop at their first `DeleteRead` step today (the delete route does not exist), each with its own run label: `#[should_panic(expected = "[run <name>] step <n> DeleteRead: the step did not settle within the settle bound: DeleteRead: the handler did not reach a guarded commit (a transaction holding a Require)")]` (`distill/red-classification.md` T4 lists the step per run). Every earlier step, including the projection of every compared variable and `Safety` at each `expect`, runs and agrees with production. The post-commit hold of `DeleteCommit`/`DeleteSupersede` is not exercised until the delete route lands. DELIVER re-runs the drivers and routes any driver defect back to DISTILL.

**DISTILL wave decision (2026-12-08): the conformance projection of a create parked at its guarded commit.** Between `CreateRead` and `CreateCommit`/`CreateConflict` the submit handler has already acquired the Service's VIP and `F` (it is the only acquirer, M5) while the model has not committed. The spec abstracts that pre-commit window (README M5), so no spec variable holds it. The driver therefore reads `fr`, `vip`, `facts`, `backends` and `prog` live from their pinned accessors during the park and never projects a cached value. The baseline read just before the request started bounds what the live read may show, one-sidedly: `facts`, `backends` and `prog` must equal the baseline (the handler writes them only after the commit); `fr` and `vip` may rise from false to true (this call's own pre-commit acquisition) and a baseline-true value must never fall. A permitted rise is excluded from the per-step comparison, by projecting the baseline value for exactly that case (what the uncommitted model holds); every other read is compared as read. A leak of the previous incarnation still fails (it is a baseline-true value, or a `facts`/`backends`/`prog` difference), and no driver bookkeeping stands in for an accessor read.

## `[REF]` Fault-injection table (testing.md § DISTILL composed-system gate)

| Contract | Production owner path | Fault stimulus | Oracle | Tier |
|---|---|---|---|---|
| Transitions are guarded (G-1, DD-2) | `LocalIntentStore::txn` via submit/stop/restart/delete handlers | N racing transitions on a stale head; stop racing delete | exactly one commit, loser re-reads (409 `conflict` only on a second conflict); no stray `/stop` | 1 (real redb) |
| Allocation ending is stage 1 (E1) | `WorkloadLifecycle` Deleting branch → worker | driver `script_stop_failure` / held stop | describe `deleting` + `EndingAllocations` until the worker ends it; never `deleted` early | 1 |
| Crash mid-teardown resumes (D11, K1, K4) | boot reclamation + convergence tick | `Node::reboot_frozen` at each of five stages of a Service delete, seeded refusals; plus the named run `crash_at_each_stage_resumes` and `quint_wd_randomized` | completes without repeating the verb; never `deleted` while anything is held (checked at every observation, and by the spec's `Safety` at every driver step); seed printed | 1 seeded |
| Failed VIP release retried from allocator state (DD-6, #211 AC) | `ReleaseServiceVip` executor → persistent allocator | allocator durable delete fails at the intent-store port | describe stays `deleting`/ReleasingAddresses; attempts paced (< 1 per 4 ticks over 300); VIP free after the fault clears | 1 |
| Release only after purge (G-4) | `ServiceMapHydrator` + `ReleaseServiceFrontend` | dataplane refuses updates for three attempts | nothing released while the dataplane holds the VIP | 1 |
| Launch race (E3, G-3) | launch lane supersession + boot reclamation, over the production `VmDriver` | `Vmm::create` parked after the claim check, delete accepted, crash, boot | no VMM opens a volume while reclaim runs; no reclaim with a Pending/Running/Draining row; delete completes | 1 |
| Reclaim failures paced (A2) | `ReclaimWorkloadVolume` executor → `VolumeBacking::reclaim` | `Held` (`hold_claim`) | stage stays `ErasingVolume`, bounded attempts, completes after drain | 1 |
| No pool never completes (DD-7) | `NoVolumePool` composed | `volumes=true`, volume-declaring workload | still Deleting at `ErasingVolume` after 900 ticks | 1 |
| Zero before release; claim held across zero (A1–A3, A8) | `LvmVolumeBacking::reclaim` | pattern across head/middle/tail, filled pool, fork+SIGKILL mid-zero, `O_EXCL` opener, probe holding the dm node | new volume over the extents reads all zeros; `Held` leaves pattern intact; kill drops the claim and the next call succeeds; `lvs` diff is one LV | 3 |
| Submit rollback on a guarded-create conflict (Acquirers) | `submit_workload` guarded create | the first of two identical submits parked at its guarded commit, a delete accepted, the commit released | refused 409 `workload_deleting`; the VIP and `F` stay held until the delete's own stage frees them; a different-spec conflict frees only its own VIP | 1 (fixed schedule; seeded exploration is the conformance driver's) |
| Late completion cannot resurrect (G-5) | `CompleteWorkloadDeletion` executor | the action dispatched against a `Deleted`, a `Declared` and an absent head | `Ok`, no key changes | 1 |
| Nothing of another workload touched (D13) | all owners | three-workload composition, universe compared every tick | set equality over heads, bodies, siblings, revisions, allocator entries, dataplane entries, rows, LVs | 1 (+3 for LVs) |

## `[REF]` Pre-requisites

DESIGN driving ports above; ADR-0381..0389; the Quint subsystem recorded evidence; guest kit prepared on the metal host (`cargo xtask metal run -- cargo xtask guest-kit-prepare`, done during this run); `volume-pool` guest profile (present). No DEVOPS matrix: project defaults.

## `[REF]` DELIVER activation notes

Every pending test activates by removing its `#[should_panic]` once the behaviour lands; the `expected` substring identifies which assertion moves next (see the "stops at a precondition" notes in `red-classification.md`; nearly every control-plane test stops at "workload delete route did not accept the request", so the first slice's activation moves them all to their next assertion). Because those tests stop at the delete precondition, the seeded schedules, ordering oracles, the paced-retry counter and D13 comparison are not proven runnable beyond it; DELIVER's first slice must re-run them and fix test bugs in the Quinn-owned bodies by routing back to DISTILL, not by weakening.

## `[REF]` Contract gaps and proposals (for the user; nothing is created or deferred without approval)

Contract gaps. Each was reported to DESIGN and is now closed by a DESIGN pin, or dispositioned as not DESIGN's:
- **G-1 Acquire ordering: closed.** Pin: "Pins the model required — Acquirers" (submit is the only acquirer: VIP and `F` before the guarded create, facts after it, rollback follows the re-decided outcome) and the spec's removal of `Acquire` (`CreateCommit` holds VIP, `F` and facts). The driver's `Acquire` handler is removed; the `vip`/`fr`/`facts` projections read production.
- **G-2 Volume composition seam: closed.** Pin: "Composition of the volume pool into the deletion path" (`BootAdapters.volume_pool`, probed and composed once in `boot_server`). The field is moved as a scaffold; `support.rs` and the conformance driver supply a `SimVolumePoolProbe` through it; the hydration and executor consumers are DELIVER.
- **G-3 Port reads through a booted server: closed.** Pin: variable-to-accessor table plus "Test support (DISTILL's to shape)". Shaped here as `ServerHandle::hydration_read_ports` (see Scaffolds). `F` is read from `AppState.frontend_addr_allocator`; the conformance driver now projects `vip`, `fr`, `facts`, `backends`, `prog`. The Tier-1 "facts evicted only after purge" oracle still uses the allocator-held proxy in the non-conformance tests (they do not need the handle).
- **G-4 `backends` and `alive`: closed.** Pin: the table names `ObservationStore::service_backends_rows(&ServiceId)` for `backends` and marks `alive` model-only (its counterpart `VmHostState::observe` is a Tier-1 oracle).
- **G-5 Unpinned names: closed.** Pins: § "Wire formats" (`TeardownStage` snake_case strings in declaration order, `DeleteOutcome` strings, `routes` = Route ids sorted and deduplicated, the 409 `workload_deleting` body and message template) and § "Lineage types" (`IntentKey::is_lineage_key(key: &[u8])`, no key constructor from raw bytes). The tests assert these exactly (`support.rs` `remaining_of`, `assert_workload_deleting`, `delete_response_routes`); the `is_lineage_key` test classifies arbitrary siblings as byte slices. Envelope and payload names follow ADR-0048 and were never a pin gap. `DeletionFacts` and the planner signature: not DESIGN contract ("Test support"); the planner's pure property tests are written with the planner in DELIVER, so no `plan_teardown`/`remaining_stages` test is authored here.
- **G-6 Sim zeroing observability and the reclaim step gate: closed (H1 option a).** Step gate on SimVolumeBacking — user-approved test support, 2026-12-07 (H1 option a). `SimVolumeBacking` gains test support only (no port method and no production type changes; the default is no gate, so an unarmed `reclaim` runs straight through): `step_reclaim(workload)` arms a per-workload gate, after which `reclaim` parks after each phase (`Begun`, `Claimed`, `Zeroed`, `Released`; the removal ends the call); `reclaim_parked_at(workload) -> Option<ReclaimPhase>` reports the park; `release_reclaim_phase(workload)` runs exactly one phase; `ungate_reclaim(workload)`. A dropped parked call (a control-plane crash) reads as not parked and the gate stays armed. The conformance driver arms it at `Init` and each `Reclaim*` step releases one phase and is checked against the spec (`ReclaimClaim` → claim held, `ReclaimZero` → claim held, `ReclaimRelease` → claim free, `ReclaimRemove` → pool reports absent, `ReclaimHeld` → the call ends `Err(Held)`, claim held, volume present, `LvKill` → the removal fails and the volume is present and inactive). Still Tier-3 only: that blocks read zero before release (the zero pass has no Sim observable; `dirty` is model-only). The pause points sit in the `reclaim` body, a RED scaffold DELIVER writes (it calls the private `park_after` after each phase); the gate's own tests are pending and proven RED (`sim_volume_backing_contract.rs`), and the no-gate default is a GUARD that holds today.
- **G-7 `DeleteCommit` / `DeleteSupersede` are one HTTP call: resolved in the driver, spec unchanged.** The trace does need the gap (`delete_during_launch_supersedes` runs `VmmSpawn` and `GuestWrite` between the commit and the supersession; `crash_at_each_stage_resumes` and `stop_racing_delete_conflicts` end the handler or the trace before the supersession). The driver maps both to the one `DELETE` call: `DeleteCommit` releases the request's guarded commit and the intent-store wrapper holds the committed transaction's return (a post-commit park at the driven port the handler persists through, the same port that parks the read), so the head has left `Declared` while the handler has not reached `supersede_workload_lane`; `DeleteSupersede` releases it. This is the real interleaving of a launch step against a committed-but-not-yet-superseding handler on a multi-threaded runtime. No DESIGN gap. Unproven until DELIVER (the head accessor stops the drivers first). `LvKill` maps to `SimVolumeBacking::fail_next_command` (a failing lvm step); the Sim's `fail_next_command` is documented only as "the next lvm command fails", so whether it leaves the volume present and inactive, which `presence` cannot show (both `Present`), is not established here: the driver waits for the claim arbiter to report the device not claimable, and the present-inactive reclaim itself is observed at Tier 3 (`volume_pool_reclaim.rs`), as the spec README states.
- **G-8 Draining and capacity-wait: unchanged, not a DESIGN gap.** Not producible under the Sim composition (nothing writes `Draining`; filling the 16,384 pool takes ~56 s): the tests drive "stop held, worker has not ended it" and a parked launch instead.

Proposals, and how the user ruled on them (final review gate round 1, 2026-12-07):
1. **Tier-3 dataplane evidence (K2): declined (ruling 2).** The purge path is unchanged existing code and `programmed_service_view_equivalence.rs` checks `SimDataplane` against the real adapter; the finalize EDD capture is the real-kernel K2 evidence. US-WD-4 AC1, DoD 3 and K2 are narrowed to Tier 1 plus the EDD capture (Changed assumptions). No Tier-3 dataplane test is authored.
2. **Gateway `ServiceAbsent` for a non-`Declared` head: a resolver unit test in `overdrive-gateway` (ruling 3)**, authored (`frontend.rs`, pending); no end-to-end test.
3. **`ServerHandle::hydration_read_ports()`: approved test support (ruling 1)**, recorded under "User approval" and in Scaffolds.
4. **US-WD-1 split (ruling 4)** into US-WD-1a / slice 01a and US-WD-1b / slice 01b; every DISTILL reference is remapped. Each slice is drivable through the production entry points: 01a through `serve` + `deploy` + `stop`/`restart` + `describe` (lifecycle `declared`, guarded transitions, the existing refusals), 01b through the delete verb, its stream and describe-after-delete.

New obligations authored in this revision (review gate, DESIGN findings that DISTILL owns): the Acquirers rollback (`acquirers_rollback.rs`, two pending tests: a conflict never frees the VIP of a Deleting workload, a different-spec conflict frees only its own) and the completion executor on a non-`Deleting` head (`completion_executor_late_success.rs`, three pending tests).

Shared guests (review S10). `shared_guest!(guest = "cgroup-default")` per test file was tried on metal for the `workload_deletion` files and **not adopted**. Sequential in-guest `serve` boots were not shown to be tolerated: two full-suite runs of `-E 'test(workload_deletion)'` each lost the shared guest of the `erase_volumes` scope under `a_data_directory_restart_over_a_volume_with_no_declared_workload_erases_nothing` (`stage guest_lost: the shared guest was lost under this test`; the owner's earlier attempt "did not return within 299.99s"), while the same module plus `head_transitions` passed in a narrower filter (23 of 23). The cause was not isolated (the scopes' guests run beside each other and tests of one scope are not serialised by anything but the owner's queue; a nextest group to serialise them would be a new lane, which is not allowed here). Per-test guests (`#[overdrive_test(guest = "cgroup-default")]`) stay; every run with them was green (73 of 73). A shared guest per file is a candidate for a follow-up once `serve` over a reused guest is shown clean.

## `[REF]` Mandate compliance and step-reuse

CM-A/Mandate 1: all control-plane tests enter through the HTTPS route or `run_server`; core/store/sim/host tests use the port or trait under contract (pure contracts), none imports internal reconciler components. Mandate 8/9/11: state-mutating tests assert before/after universes over port-exposed names (`support.rs` `Universe`); PBT only at layers 1–2 (core, sim); Tier-3 and shape-A sad paths are named examples. Mandate-12 (SSOT via types/services/DSL) is Python-pilot machinery with no Rust equivalent in this repo; the Rust analogue is the shared `support.rs` harness (one set of typed helpers used by 8 files), recorded here as the informational reuse measure. Mandate 10 Tier B: the journey is state-machine-shaped and is covered by the Quint driver (`RuleBasedStateMachine` equivalent) rather than a separate PBT file.
