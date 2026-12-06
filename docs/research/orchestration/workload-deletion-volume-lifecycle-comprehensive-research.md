# Research: Workload deletion and volume lifecycle (R2, R5)

**Date**: 2026-12-06 | **Researcher**: nw-researcher (Nova) | **Confidence**: Medium-High (R2), Medium (R5) | **Sources**: 22

Scope: how other platforms treat the data of a workload-owned volume when the workload is deleted (R2), and how they treat volumes with no live owner (R5), then design options for Overdrive. Overdrive's current model is taken from `docs/feature/workload-deletion/feature-delta.md` (R2, R5, OQ7) and `docs/feature/node-local-persistent-volume/feature-delta.md`.

## Executive Summary

1. **The user's recollection is right for every platform with a real volume concept.** Kubernetes PV/PVC, Nomad (host and CSI), Fly Volumes, Docker named volumes, EC2 data volumes (when attached after launch) and Railway all model the volume as an object that outlives the workload, with its own delete verb. Deleting the workload does not delete the data by default on any of them.
2. **The exceptions are all "volume is part of the workload" cases, and they all say so explicitly.** Kubernetes generic ephemeral volumes, ECS service-managed EBS volumes ("always deleted upon task termination"), EC2 root volumes, Docker anonymous volumes with `rm -v`, and StatefulSet with `whenDeleted: Delete`. In each, destruction is either tied to an opt-in flag or to a volume the user never named or declared as durable.
3. **Where deletion destroys data on demand, a confirmation gate is the norm.** Fly (`volumes destroy`: per-volume prompt, `--yes` required without a TTY, "fly volumes fork" suggested first), Docker (`volume prune` prompt, `-f`), Docker Compose (`down -v` is opt-in), EC2 (console confirmation, termination protection). Soft-delete or snapshot grace is present on Fly (snapshots 5 days default, volume ID retrievable 24 h), Railway (reported 48 h, dashboard only, forum evidence), and Render (7-day snapshots).
4. **No platform auto-erases unowned volumes.** Kubernetes Retain leaves a Released PV for a human; Docker volumes are never auto-removed and prune is explicit; Fly bills unattached volumes until destroyed; EBS preserved volumes "continue to incur charges". The only automatic orphan cleanup found is for transient pod directories (kubelet), not for durable data.
5. **Overdrive differs structurally.** There is no separate volume object, so "retain on delete" means either keeping an invisible LV with no handle (the name is a hash, so it cannot be mapped back to an id) or introducing an object. This is the core tension in R2.

## Research Methodology

**Search Strategy**: official vendor docs fetched directly (kubernetes.io, developer.hashicorp.com, docs.fly.io, docs.docker.com, docs.aws.amazon.com), web search for gaps. Repo documents read for Overdrive's current model.
**Source Selection**: Types: official docs (primary), vendor forums and bug trackers (secondary, flagged). Cross-referencing: each platform's claim is checked against a second page of the same vendor where possible; independent cross-vendor agreement is used for the general pattern (Finding 1).
**Quality Standards**: Primary docs preferred. Claims resting on forum posts, search summaries, or general knowledge are marked **[unverified]** or Low confidence. No source-code citations were obtained this round (see Knowledge Gaps).

## Findings

### Finding 1: Platform comparison (R2)

| Platform | Volume first-class object? | Default on workload delete | Opt in/out | Confirmation / safety | Snapshot / soft-delete / grace |
|---|---|---|---|---|---|
| Kubernetes PV/PVC | Yes (PV, PVC separate from Pod) | Pod delete never touches PVC. PVC delete then follows PV `reclaimPolicy`: static PV default Retain; dynamically provisioned inherits StorageClass, "defaults to `Delete`" | `persistentVolumeReclaimPolicy`, StorageClass `reclaimPolicy` | Finalizers block deleting in-use PVC/PV (in-use protection) | None built in; VolumeSnapshot is separate |
| Kubernetes StatefulSet | PVCs created from `volumeClaimTemplate`, owned by nothing by default | **Retain** (docs: deleting or scaling down "will _not_ delete the volumes ... data safety ... more valuable than an automatic purge") | `persistentVolumeClaimRetentionPolicy.whenDeleted` / `whenScaled` = Retain \| Delete (stable v1.32) | Opt-in is the safety; implemented via ownerReferences + GC after pod terminates | None |
| Kubernetes generic ephemeral volume | No, tied to Pod | Deleted with the Pod: controller "ensures that the PersistentVolumeClaim gets deleted when the Pod gets deleted" | Choose ephemeral vs PVC at declaration time | n/a | n/a |
| Nomad dynamic host volume | Yes (`volume create`/`register`, job claims by `source`) | Volume survives job stop; example cleanup is "stop job, then `nomad volume delete -type host`" | `volume delete` is explicit; deletion removes data only if a plugin manages it ("only volumes with plugins are deleted", others only deregistered) | Delete "fails if the volume is still in use by an allocation"; `-force` only for GC'd node | None found |
| Nomad CSI | Yes | Same: separate lifecycle, delete requires Controller-capable plugin and no use | `volume delete` / `deregister` | In-use check | Plugin-dependent snapshots |
| Fly.io | Yes (`fly volumes`, volume ID) | Destroying a Machine leaves an "unattached" volume that any new Machine can pick up; attached volumes cannot be destroyed | `fly volumes destroy`; removing `[mounts]` replaces the Machine without the volume | Per-volume confirm; `--yes` required without a TTY; "To keep a copy ... run `fly volumes fork` first" | Daily snapshots, 1-60 days (5 default); "may still be restorable for a limited time"; volume ID retrievable 24 h after delete |
| Fly.io app destroy | n/a | Docs for `fly apps destroy` say "permanently destroy" and mention only a Tigris bucket; **volume fate not stated** (gap) | `--yes` skips prompts | Per-app prompt | n/a |
| Docker / Compose | Yes for named volumes | `docker rm` keeps named volumes; `-v` removes only anonymous ones ("if a volume was specified with a name, it will not be removed"). `compose down` keeps both unless `-v`, which removes named and anonymous | `rm -v`, `down -v`, `--rm` (removes anonymous on exit) | `volume prune` prompts "Are you sure ... [y/N]", `-f` skips | None |
| AWS EC2 / EBS | Yes (EBS volume) | Per-volume `DeleteOnTermination`: root at launch = Delete; data volume attached at launch via console = Preserve, via CLI = Delete; attached after launch = Preserve | Attribute set at launch or modified later | Termination protection; console confirm; "Terminating an instance is permanent and irreversible" warning | Snapshot after termination is possible for preserved volumes |
| ECS / Fargate | Task-managed EBS is tied to the task | Service-managed volumes "aren't preserved and are always deleted upon task termination"; at most one volume per task, must be new (snapshot-seeded) | None for service tasks; standalone tasks differ [unverified] | n/a | Snapshots seed new volumes |
| Render | Disk attached to service | Fate on service delete not stated in fetched page (gap) | n/a | n/a | Snapshots roughly daily, kept 7 days |
| Railway | Yes (volume object, `railway volume`) | Forum reports conflict: some say a volume survives service delete, one says it was unrecoverable (**Low**) | Dashboard or API volume delete | n/a | Reported 48 h soft-delete for dashboard deletes, API reported immediate (**Low**, community posts) |
| Firecracker | No: the VMM takes a host-provided backing file or block device per drive | Host tooling owns the lifecycle [unverified, doc fetch 404] | n/a | n/a | n/a |

**Evidence (key quotes)**
- StatefulSet: "Deleting and/or scaling a StatefulSet down will _not_ delete the volumes associated with the StatefulSet. This is done to ensure data safety, which is generally more valuable than an automatic purge of all related StatefulSet resources." and "The default for policies is `Retain`."
- PV Retain: "When the PersistentVolumeClaim is deleted, the PersistentVolume still exists and the volume is considered 'released'. But it is not yet available for another claim because the previous claimant's data remains on the volume."
- Fly: "When you destroy a volume, you permanently delete all its data. There is no undo."
- EC2: "Preserved volumes continue to incur charges ... To avoid incurring charges, you must delete the volume."

**Sources**: [K8s StatefulSet](https://kubernetes.io/docs/concepts/workloads/controllers/statefulset/), [K8s Persistent Volumes](https://kubernetes.io/docs/concepts/storage/persistent-volumes/), [K8s ephemeral volumes](https://kubernetes.io/docs/concepts/storage/ephemeral-volumes/), [Nomad volume delete](https://developer.hashicorp.com/nomad/commands/volume/delete), [Nomad dynamic host volumes](https://developer.hashicorp.com/nomad/docs/stateful-workloads/dynamic-host-volumes), [Nomad host volume spec](https://developer.hashicorp.com/nomad/docs/other-specifications/volume/host), [Fly volume manage](https://docs.fly.io/volumes/volume-manage), [Fly volumes destroy](https://docs.fly.io/flyctl/volumes-destroy), [Fly apps destroy](https://docs.fly.io/flyctl/apps-destroy), [Fly volumes overview](https://docs.fly.io/volumes/overview/), [docker rm](https://docs.docker.com/reference/cli/docker/container/rm/), [compose down](https://docs.docker.com/reference/cli/docker/compose/down/), [Docker volumes](https://docs.docker.com/engine/storage/volumes/), [EC2 terminate](https://docs.aws.amazon.com/AWSEC2/latest/UserGuide/terminating-instances.html), [EC2 preserve volumes](https://docs.aws.amazon.com/AWSEC2/latest/UserGuide/preserving-volumes-on-termination.html), [ECS EBS](https://docs.aws.amazon.com/AmazonECS/latest/developerguide/ebs-volumes.html), [Render disks](https://render.com/docs/disks), [Railway threads (forum)](https://station.railway.com/questions/platform-recovery-copy-retention-for-del-2e930879).
**Confidence**: High for K8s, Nomad, Fly volumes, Docker, EC2, ECS (official, multiple vendors agree on the pattern). Low for Railway (forum only). Firecracker: unverified.
**Analysis**: Two patterns recur. (a) Volume as separate object, workload delete never destroys data, destruction is a separate, confirmed verb. (b) Volume declared as part of the workload with deletion coupled to workload life, and then always explicit at declaration or by flag (`whenDeleted`, `DeleteOnTermination`, `rm -v`, `down -v`). Pattern (b) is closest to Overdrive's embedded `[vm.volume]`; the closest analogue is the StatefulSet `volumeClaimTemplate` (volume declared inside the workload spec, owned by the workload) and that platform chose **Retain by default with an opt-in Delete**, not delete-with-ack.

### Finding 2: Interface shape of the opt-in differs by where the choice lives

| Where the destroy decision is made | Examples | Property |
|---|---|---|
| At declaration (spec) | K8s `persistentVolumeClaimRetentionPolicy`, EBS `DeleteOnTermination`, ephemeral vs PVC | Durable intent; delete verb needs no flag; changes data fate without an extra operator step |
| At the delete call (flag) | `docker rm -v`, `compose down -v`, `fly ... --yes` (confirm only) | Operator decides at the moment; a script must carry the flag |
| Separate verb on the volume | `nomad volume delete`, `fly volumes destroy`, `docker volume rm/prune`, `kubectl delete pv/pvc` | Needs a volume handle (ID or name) |

**Confidence**: Medium-High (derived from Finding 1 sources, cross-vendor).
**Analysis** (interpretation): Overdrive's R2 option (b), a refusal unless an ack flag is passed, is a *confirmation* gate (Fly/Docker prune style), not a retain/delete policy. No researched platform uses "refuse and name the size" exactly; the nearest are the Fly prompt and EC2 termination protection. A flag that *selects* destroy (`rm -v`, `down -v`, `whenDeleted: Delete`) with default retain is the more common pattern.

### Finding 3: Orphaned volumes (R5)

| Platform | Orphan state | Automatic action | Operator action | Evidence quality |
|---|---|---|---|---|
| Kubernetes, Retain | PV "Released", data intact, not reusable | **None.** Needs manual steps: delete PV, clean data, delete storage asset | `kubectl`, or recreate a PV pointing at the same asset | Official |
| Kubernetes, Delete | PV and asset removed with PVC | Controller-driven | none | Official |
| Kubelet orphaned pod volumes | Pod gone, pod directory and mounts remain on the node | Kubelet housekeeping removes the **pod directory** and unmounts, logs "Orphaned pod ... found, but volume paths are still present on disk" when it cannot; it does **not** delete the backing PV data | Admins script cleanups; Longhorn KB documents a manual `vol_data.json` workaround (pre-1.28) | Secondary (bug trackers, vendor KB); mechanism not read in source |
| Docker | Unreferenced volume stays "available to Docker and isn't removed automatically" | None | `docker volume prune` (anonymous only by default; `--all` adds named), prompt unless `-f` | Official |
| Nomad | Volume with no claims stays registered | None found | `nomad volume delete`; `-force` for state of a GC'd node | Official for delete; orphan policy is a **gap** |
| Fly | Unattached volume stays, usable by next Machine | None | `fly volumes destroy`; billed at provisioned capacity while unattached; `pending_destroy` volumes stop accruing | Search summary of Fly pricing/billing docs (Medium) |
| EC2/EBS | Preserved volume | None | Delete volume or snapshot; "continue to incur charges" | Official |
| ECS | Not applicable (task-managed volumes always deleted) | Deleted with task | none | Official |

**Evidence**: Docker: "When no running container is using a volume, the volume is still available to Docker and isn't removed automatically." K8s Retain: manual three-step reclamation.
**Confidence**: High that no platform erases unowned durable volumes automatically (K8s, Docker, EBS, Fly, Nomad all agree, 5 independent vendors). Medium for kubelet detail.
**Analysis**: The platforms avoid the R5 problem structurally: because the volume is its own object, "orphan" is just "unattached", which is visible in a list and costs money, so the operator is nudged to act. Overdrive has no list and no handle; the R5 concern ("reconciler erases every volume without a declared workload and a data-directory wipe becomes data loss") is exactly the failure the others prevent by never auto-deleting. This supports R5 option (a)/(c) over (b).

### Finding 4: Overdrive's current constraints that shape the options

| Fact (source) | Consequence |
|---|---|
| Volume = LV `ovd-<sha256(WorkloadId)[..32]>`; no volume object, API, list or status row (volume feature-delta; workload-deletion feature-delta inventory) | A retained volume has no operator-visible handle and no id recoverable from the LV name |
| A data-directory wipe (documented single-cut upgrade) leaves LVs whose workloads were never deleted; operator expects redeploy to attach old data (workload-deletion R5) | Same-id redeploy re-attaching data is a feature in that path, so "retain" has a consumer today |
| Delete is irreversible; operator server does not verify client certs (#81) (OQ9) | A destructive default has no authority gate behind it |
| Single node, appliance OS, no operator shell (CLAUDE.md) | A retained-but-unlisted LV cannot be cleaned by hand, so retain without a surface becomes permanent pool leak |
| Same-id redeploy after delete must be a first deploy (D8) | If data is retained, a same-id redeploy would silently inherit it, which contradicts "first deploy" unless the volume is keyed to something else |

**Confidence**: High (repo documents). This table is fact from repo; its implications are interpretation.

## Design options (interpretation, not decision)

| # | Option | R2 outcome | R5 outcome | Pros | Cons / cost | Precedent |
|---|---|---|---|---|---|---|
| A | Embedded, delete erases, always (R2 a) | Delete destroys; output names what was reclaimed | Reclaim only on recorded delete; report unattributable | Smallest surface; matches Overdrive's "no separate object" model; same-id redeploy is a clean first deploy | Highest data-loss risk one word from `job stop`; no platform that has a durable named volume does this by default | ECS service volumes, K8s ephemeral volumes (but those are declared ephemeral) |
| B | Embedded, delete erases, behind ack flag (R2 b, current recommendation) | Refuses unless `--yes`; refusal names size | as A | Non-interactive, refusal changes nothing; cheap; keeps embedded model | Adds a flag surface; a script that carries `--yes` loses the protection; is a confirmation gate, not a policy | Fly `--yes` required without TTY, EC2 termination protection |
| C | Embedded, **retain by default**, opt-in erase at delete (`--delete-volume`) or in spec (`retention = "delete"`) | Delete keeps the LV; opt-in destroys | A retained LV is an orphan by construction; needs a way to name and reclaim it, or it leaks forever | Matches StatefulSet (`whenDeleted: Retain` default) and Docker `rm -v`; safest default; same-id redeploy can re-attach (matches wipe path) | Contradicts D8 ("redeploy is a first deploy") unless re-attach is accepted; needs a volume handle for R5 or the retained LV is unreachable on an appliance with no shell; adds a second delete verb | K8s StatefulSet, Docker, Nomad, Fly |
| D | Separate volume object with independent lifecycle (`overdrive volume list/delete`) | Workload delete never touches data; `volume delete` is explicit | Orphan = unattached volume, listable, reclaimable; resolves R5 cleanly | The pattern on every platform surveyed; R5 disappears (no unattributable LV once names are stored) | Largest scope: new object, API, status row, store, attach semantics; contradicts the shipped "no volume object" decision and the one-volume-per-workload design (#364 is out of scope); needs a design pass | K8s PV/PVC, Nomad, Fly, EBS |
| E | Soft-delete with grace period (rename/mark LV `reclaiming-<ts>`, erase after N days, restore verb) | Delete is reversible within grace | Marked LVs are a known set; reconciler erases only expired marks | Fly/Railway-style safety net; recoverable mistakes | Consumes pool space for the grace; needs timestamp, reaper, restore verb, and a clock-driven reconciler (design.md, Quint model); `reclaiming` marker in E2 collides in meaning | Fly (24 h ID window, 5-day snapshots), Railway (48 h, reported) |
| F | Hybrid: B now, record a delete tombstone that keeps the volume name→id mapping | as B | Lets R5 attribute LVs to ids that were deleted or wiped | Enables reporting by id | Persisting a hash-to-id map is new state; not required if R5 stays "report, never erase" | Interpretation only |

R5 sub-options (independent of the R2 choice):

| R5 option | Evidence stance | Risk |
|---|---|---|
| (a) reclaim only LVs with a recorded delete request; report, never erase, unattributable | Matches "no platform auto-erases unowned durable data" (Finding 3) | Report needs a surface: with no volume list, "report" means a log, health event, or `serve` boot line [open] |
| (b) erase every LV without a declared workload | No precedent found; opposite of K8s Retain, Docker, Fly, EBS | Turns a documented upgrade (data wipe) into data loss |
| (c) never auto-reclaim, only on explicit per-delete | Docker-prune-like | Crash window after "delete accepted, intent gone, volume not erased" leaks space unless a delete record exists, which is (a) |

## Recommendation

**R2: B (delete erases behind an ack flag), with C's inverse kept as the declared fallback only if the user wants platform-convention retain.** Confidence: **Medium**.

Reasoning:
- Overdrive embeds the volume in the workload spec and has no volume object. Option D is the evidence-backed norm but contradicts a shipped decision and is the largest scope; recommend it only if the user wants volumes to outlive workloads as a product capability.
- Option C looks safest and matches StatefulSet, but on an appliance with no shell and no volume list it creates an invisible permanent leak and silently weakens D8. It becomes viable only together with D (a handle).
- Option B's ack flag is weaker than the platform norm (retain by default), so the honest framing is: it protects against accidental invocation, not against intended-but-regretted deletion. If recoverability is the goal, E is the evidence-backed addition (Fly/Railway grace), at real design cost; do not take B and call it a soft delete.
- Ask the user one outcome-changing question: "should a deleted workload's data ever be recoverable?" No means B. Yes means E (grace) or D (separate object).

**R5: option (a)** (reclaim only on recorded delete; report, never erase, unattributable). Confidence: **Medium-High**. Five independent platforms never auto-erase unowned durable volumes, and a data-directory wipe is a documented Overdrive path where erase-by-default loses data. The one open item is the reporting surface, since Overdrive has no list: the report must reach the operator somewhere observable (boot health event or log), which is a DESIGN decision, not evidence-settled.

## Source Analysis

| Source | Domain | Reputation | Type | Accessed | Cross-verified |
|---|---|---|---|---|---|
| K8s StatefulSet docs | kubernetes.io | High | official | 2026-12-06 | Y |
| K8s Persistent Volumes docs | kubernetes.io | High | official | 2026-12-06 | Y |
| K8s ephemeral volumes docs | kubernetes.io | High | official | 2026-12-06 | N (single page, partially truncated) |
| Nomad volume delete / host volume / dynamic host volumes | developer.hashicorp.com | High | official | 2026-12-06 | Y (3 pages) |
| Fly volume manage / volumes destroy / apps destroy / overview | docs.fly.io | High | official | 2026-12-06 | Y |
| Fly pricing and billing | fly.io (via search summary) | Medium-High | official via secondary summary | 2026-12-06 | N |
| Docker rm / compose down / volume prune / volumes | docs.docker.com | High | official | 2026-12-06 | Y |
| EC2 terminate / preserve volumes | docs.aws.amazon.com | High | official | 2026-12-06 | Y |
| ECS EBS volumes | docs.aws.amazon.com | High | official | 2026-12-06 | N |
| Render disks | render.com | Medium-High | official | 2026-12-06 | N |
| Railway Station threads | station.railway.com | Medium | community forum | 2026-12-06 | N (conflicting) |
| Red Hat bugzilla, Longhorn KB (kubelet orphans) | bugzilla.redhat.com, longhorn.io | Medium | bug tracker / vendor KB | 2026-12-06 | N |
| Overdrive feature-deltas | repo | High (for current model) | internal | 2026-12-06 | Y |

Reputation: High 11 (69%), Medium-high 2 (13%), Medium 3 (19%). Avg approx 0.88.

## Knowledge Gaps

### Gap 1: Fly app destroy and volumes
**Issue**: the `fly apps destroy` page does not state volume fate. **Attempted**: docs.fly.io apps-destroy, volume-manage, overview. **Recommendation**: check Fly forum or flyctl source before citing.

### Gap 2: Nomad orphaned and unclaimed volume policy
**Issue**: no official statement on stopped-job volumes or garbage collection of unclaimed dynamic host volumes. **Attempted**: four Nomad doc pages, one search. **Recommendation**: read Nomad source (`nomad/volumewatcher`, `client/hostvolumemanager`) for claim GC.

### Gap 3: Kubernetes kubelet orphan cleanup and source
**Issue**: mechanism sourced from bug trackers, not upstream docs or code. **Attempted**: web search only. **Recommendation**: read `pkg/kubelet/kubelet_volumes.go` (`cleanupOrphanedPodDirs`) at a pinned commit; the task asked for file+commit citations and none were obtained for any platform.

### Gap 4: Firecracker-based platforms, Heroku
**Issue**: Firecracker block-io doc fetch returned 404; Heroku not researched (no persistent volumes on dynos, general knowledge, **[unverified]**). **Recommendation**: fetch `docs/api_requests/block-io.md` on the correct branch; Fly Machines (Firecracker) are covered above.

### Gap 5: Railway and Render service-delete behaviour
**Issue**: only forum reports (Railway) or nothing (Render). **Recommendation**: use only as weak signal.

## Conflicting Information

### Conflict 1: Does a Railway service delete remove its volume?
**Position A**: volume survived service delete via CLI or dashboard. **Position B**: a Postgres volume was unrecoverable after service delete. Both from community threads, Medium reputation, unverifiable. **Assessment**: unresolved; excluded from the recommendation's evidence.

### Conflict 2: Fly "retention" claims
Volume snapshots default 5 days (overview) and "volume ID retrievable 24 h after deletion" (volume-manage) are consistent but different clocks. Not a contradiction; noted so a design does not cite one for the other.

## Recommendations for Further Research

1. Read kubelet and StatefulSet controller source at pinned commits to replace the secondary sources in Finding 3.
2. Read Nomad volumewatcher for claim GC to settle the orphan policy.
3. If option E is of interest, research LVM thin-snapshot or rename-and-reap patterns for the grace period (pool space cost, `lvrename` atomicity), grounded in `vendors/linux` where kernel behaviour matters.

## Full Citations

[1] Kubernetes. "StatefulSets". https://kubernetes.io/docs/concepts/workloads/controllers/statefulset/. Accessed 2026-12-06.
[2] Kubernetes. "Persistent Volumes". https://kubernetes.io/docs/concepts/storage/persistent-volumes/. Accessed 2026-12-06.
[3] Kubernetes. "Ephemeral Volumes". https://kubernetes.io/docs/concepts/storage/ephemeral-volumes/. Accessed 2026-12-06.
[4] HashiCorp. "nomad volume delete". https://developer.hashicorp.com/nomad/commands/volume/delete. Accessed 2026-12-06.
[5] HashiCorp. "Use dynamic host volumes". https://developer.hashicorp.com/nomad/docs/stateful-workloads/dynamic-host-volumes. Accessed 2026-12-06.
[6] HashiCorp. "Host volume specification". https://developer.hashicorp.com/nomad/docs/other-specifications/volume/host. Accessed 2026-12-06.
[7] Fly.io. "Manage volumes". https://docs.fly.io/volumes/volume-manage. Accessed 2026-12-06.
[8] Fly.io. "fly volumes destroy". https://docs.fly.io/flyctl/volumes-destroy. Accessed 2026-12-06.
[9] Fly.io. "fly apps destroy". https://docs.fly.io/flyctl/apps-destroy. Accessed 2026-12-06.
[10] Fly.io. "Volumes overview". https://docs.fly.io/volumes/overview/. Accessed 2026-12-06.
[11] Fly.io. "Pricing". https://fly.io/pricing.md (via search summary). Accessed 2026-12-06.
[12] Docker. "docker container rm". https://docs.docker.com/reference/cli/docker/container/rm/. Accessed 2026-12-06.
[13] Docker. "docker compose down". https://docs.docker.com/reference/cli/docker/compose/down/. Accessed 2026-12-06.
[14] Docker. "docker volume prune". https://docs.docker.com/reference/cli/docker/volume/prune/. Accessed 2026-12-06.
[15] Docker. "Volumes". https://docs.docker.com/engine/storage/volumes/. Accessed 2026-12-06.
[16] AWS. "Terminate Amazon EC2 instances". https://docs.aws.amazon.com/AWSEC2/latest/UserGuide/terminating-instances.html. Accessed 2026-12-06.
[17] AWS. "Preserve data when an instance is terminated". https://docs.aws.amazon.com/AWSEC2/latest/UserGuide/preserving-volumes-on-termination.html. Accessed 2026-12-06.
[18] AWS. "Use Amazon EBS volumes with Amazon ECS". https://docs.aws.amazon.com/AmazonECS/latest/developerguide/ebs-volumes.html. Accessed 2026-12-06.
[19] Render. "Persistent Disks". https://render.com/docs/disks. Accessed 2026-12-06.
[20] Railway community. "Platform recovery-copy retention for deleted volume data". https://station.railway.com/questions/platform-recovery-copy-retention-for-del-2e930879. Accessed 2026-12-06.
[21] Longhorn. "Failure to delete orphaned Pod volume directory". https://longhorn.io/kb/troubleshooting-failure-to-delete-orphaned-pod-volume-directory/. Accessed 2026-12-06.
[22] Red Hat. Bugzilla 1510167 (orphaned pod volume paths). https://bugzilla.redhat.com/show_bug.cgi?id=1510167. Accessed 2026-12-06.
Internal: `docs/feature/workload-deletion/feature-delta.md` (R2, R5, OQ7, inventory), `docs/feature/node-local-persistent-volume/feature-delta.md`.

## Research Metadata
Duration: about 25 turns | Examined: ~35 pages | Cited: 22 | Confidence: High 55%, Medium 35%, Low 10% | Output: docs/research/orchestration/workload-deletion-volume-lifecycle-comprehensive-research.md
