# Research: Deletion, history and audit of desired and observed state

**Date**: 2026-12-06 | **Researcher**: nw-researcher (Nova) | **Confidence**: High for the cross-system patterns, Medium for the Overdrive mapping | **Sources**: 33 cited (about 26 fetched in full or in part, the rest search snippets)

## Executive Summary

Across about twenty systems, deletion is almost never a plain erase. It is one of three things: (1) a new fact appended to history (Datomic retraction, S3 delete marker, Kafka and Cassandra tombstone, Kurrent hard delete, SQL Server history row, AWS Config configuration item); (2) a visible pending state that holds the name and the object until dependents are released (Kubernetes `deletionTimestamp` plus finalizers, Azure Key Vault soft delete); or (3) a bounded-retention garbage collection of already-terminal records (Nomad, Temporal, Git, etcd, CockroachDB, Spanner). Hard erase is a separate, deliberate, usually privileged second step (Datomic excision, XTDB evict, Key Vault purge, Nomad `-purge`, crypto-shredding) and is documented as the exception.

History of desired and observed state is nearly always split across two surfaces: a current-state store (optionally versioned), and a separate audit stream that records the action and the actor (Kubernetes etcd vs audit log; AWS Config vs CloudTrail; GCP Asset Inventory vs audit logs; Azure Resource Graph changes vs Activity Log). The state-history surface answers "what was it, when"; the audit surface answers "who did what". Re-created entities avoid inheriting old history through a system-minted incarnation id that is distinct from the user-chosen name (Kubernetes UID, Temporal Run Id, etcd `create_revision`, S3 version id, CRDT causal length). Every tombstone has a retention floor tied to the slowest reader or replica (Kafka consumer scan, Cassandra repair interval).

For Overdrive the patterns map onto three separable decisions: a pending-delete marker in the intent store that plays the finalizer role (this also answers R1/E1 "refuse redeploy meanwhile"); a system-minted incarnation id that scopes observation rows and Views so no delete operation on a gossip-merged last-write-wins store is required; and a small bounded deletion ledger that records the occurrence of the delete (with the actor explicitly unattributed until GH #81). Recommendation and confidence are in the synthesis. This document does not decide for the project.

## Research Methodology
**Search Strategy**: official documentation per system (fetched), plus targeted web searches where a page could not be fetched. Fetch results were treated as untrusted input; where the fetch tool supplied "general knowledge" instead of page text, the claim is marked [unverified] or dropped.
**Source Selection**: Types: official docs (high), academic (arXiv, ACM), martinfowler.com and github.com (medium-high). Domains from `.nwave/trusted-source-domains.yaml`, extended by the requester (datomic, kafka/confluent, cockroachlabs, postgresql, temporal, git-scm, kurrent, hashicorp).
**Quality Standards**: 2 or more independent sources per cross-cutting pattern; one authoritative source per system row. Search-snippet-only rows are flagged Low-Medium.

## Per-family findings

Legend for the audit column: **Y** = audit is a separate surface from state; **N** = history is the state; **P** = partial.

### Event sourcing and logs

| System | Delete semantics | History model | Incarnation id | Retention / hard erase | Audit separate from state? |
|---|---|---|---|---|---|
| Event sourcing (Fowler; Azure pattern) | A delete is a new event; "the only way to update an entity or undo a change is to add a compensating event" [ES2] | Immutable append-only log is the record; current state derived by replay or projection [F1, ES2] | Per-entity stream id; no built-in incarnation (not stated) | Immutability conflicts with erasure: "Deleting events outright breaks stream integrity". Options: keep personal data outside events, or crypto-shred with a per-subject key; the latter "requires robust key management" [ES2] | N: the log is the audit trail [F1, ES2] |
| Kurrent / EventStoreDB | Soft delete sets `$tb` to max int64, stream name reusable, new events continue from the previous revision plus one; hard delete appends a tombstone and "prevents stream recreation or further appends" (`StreamDeleted`/410) [KU2] | Per-stream append-only | Stream revision (soft-delete keeps numbering, so the revision is not a fresh incarnation) | Events removed only at the next scavenge; for hard delete the tombstone stays [KU2] | N |
| Kafka compaction (Confluent design doc) | Null-value record is a tombstone; compaction keeps at least the final state per key [KF1] | Log of records; compacted topic = last value per key | Offset, not an incarnation | Tombstones kept `delete.retention.ms` (default 24 h) "to prevent tombstones from being collected before a consumer completes their scan"; a consumer that reaches the log head later "can miss" the delete marker [KF1] | N |
| CQRS projections | Projection rows are derived; deleting one does not change the log [ES2, F1] | Event store + read models | n/a | Rebuild projection from log | N |

### Immutable and temporal databases

| System | Delete semantics | History model | Incarnation id | Retention / hard erase | Audit separate from state? |
|---|---|---|---|---|---|
| Datomic | Retraction is a new datom with op flag false; the original is unchanged [D1] | Immutable datoms (entity, attribute, value, tx, op); as-of and history views [D1] | Entity id plus tx; a re-asserted fact is a new datom | Excision: "complete removal of a set of datoms matching a predicate", outside the transaction timeline, asynchronous, irreversible, for privacy or retention; "should never be used to correct erroneous data"; excision records themselves cannot be removed [D2] | N (tx history is the audit) |
| SQL Server system-versioned temporal | DELETE moves the previous row into the history table with `ValidTo` set; the current table row is removed [MS1] | Current table + history table, system-managed period columns [MS1] | Business primary key (no incarnation; a re-inserted key starts a new period) | History retention policy exists in the product [not fetched: gap]; hard erase is an explicit operation outside versioning | P: gives "when" and prior values, not "who" on the documented mechanism [MS1] |
| XTDB | Delete hides data from the current perspective only; `evict` removes versions in a valid-time window [X1, search snippets] | Bitemporal (valid time, system time) | Document id | Evict is the hard-erase path; community reports it adds a tombstone and can grow disk; 1.x vs 2.x differ [X1] | N |
| Amazon QLDB | Retired 2025-07-31 [Q1]; redaction of revisions was added in 2022 [Q1] | Ledger with revision history | Document id | Redaction | N. Historical evidence only |
| CockroachDB MVCC | MVCC GC removes old versions after `gc.ttlseconds` (cluster, database or table); protected timestamps hold GC for backups and changefeeds [CR1] | MVCC versions bounded by TTL; time-travel reads "as far back as your garbage collection period" [CR1] | HLC timestamp per version | TTL bound is the retention | N |
| Spanner | Version retention one hour by default, up to seven days [SP1] | MVCC | Commit timestamp | `earliest_version_time` bounds recovery [SP1] | N |
| etcd | DELETE event carries the deletion revision; deleting resets the key's `version` to 0 and a recreated key gets a new `create_revision` [E1] | Global 64-bit revision counter; `create_revision`, `mod_revision`, `version` [E1] | `create_revision` is the incarnation marker [E1] | Compaction discards old revisions; reads at compacted revisions return `ErrCompacted`; watches from a compacted revision are cancelled [E1] | N |

### Version control

| System | Delete semantics | History model | Incarnation id | Retention / hard erase | Audit separate from state? |
|---|---|---|---|---|---|
| Git | Deleting a file is a new commit; the old content stays in history | Content-addressed commit DAG | Commit hash | Rewriting history (amend, rebase) leaves old commits reachable via reflog; unreachable objects pruned after `gc.pruneExpire` (default 2 weeks); reflog 90 days, 30 days for unreachable [G1] | N |

### Cloud control planes and configuration history

| System | Delete semantics | History model | Incarnation id | Retention / hard erase | Audit separate from state? |
|---|---|---|---|---|---|
| AWS Config vs CloudTrail | Config creates a configuration item "whenever a bucket is created, updated, or deleted" [AC2]; CloudTrail records the API call and who made it [CT1] | Config: configuration items = point-in-time views, history per resource, snapshots [AC2]. CloudTrail: events | Resource id or ARN [AC2] | CloudTrail event history is "immutable" for 90 days; trails to S3; Lake up to 3,653 days [CT1]; log file integrity validation uses SHA-256 and signed digest files, so modification or deletion is detectable [CT2] | **Y** (two services) |
| GCP Asset Inventory vs audit logs | "Create, update, and delete history for assets is kept for up to 35 days" [GA1] | Time series of asset state | Asset name | 35 days [GA1]; relation to Cloud Audit Logs not on the fetched page | Y (by product split; the pairing is not stated on the page: gap) |
| Azure Resource Graph changes vs Activity Log | A `changes` record is created on create, update and delete with `changeType`, `changedBy`, `clientType`, `correlationId`; "Snapshots are not currently supported for deleted resources" [AZ1] | Change records with property diffs | Resource id | Retention not on fetched page (gap). `changedBy` can be "Unspecified" or "System" when no identity exists [AZ1] | **Y** |
| Azure Key Vault soft delete | A delete puts the vault or object in a deleted state; only list, recover or purge work; "You can't reuse the name of a key vault that was soft-deleted, until the retention period expires" [AKV1] | State = deleted with recovery metadata | Name is held; recovery restores the same object | Retention 7 to 90 days (default 90); purge is a second operation needing its own permission; purge protection blocks purge until retention ends [AKV1] | P |
| Amazon S3 versioning | A simple DELETE adds a delete marker that "becomes the current version"; GET returns 404 with `x-amz-delete-marker: true`; markers appear only in version listings [S3-1] | Every PUT and every delete marker gets a version id | `versionId` [S3-1] | Permanent delete of a specific version is a distinct request | N |

### Infrastructure as code

| System | Delete semantics | History model | Incarnation id | Retention / hard erase | Audit separate from state? |
|---|---|---|---|---|---|
| Terraform | State stores "bindings between objects in a remote system and resource instances declared in your configuration"; destroy removes the binding [TF1] | Current state file plus one `.backup` locally [TF1]; versioned history is a backend property | Remote object id in the binding | Backend dependent (not on fetched page: gap) | Y: state is not an audit log |

### Durable execution

| System | Delete semantics | History model | Incarnation id | Retention / hard erase | Audit separate from state? |
|---|---|---|---|---|---|
| Temporal | Closed execution stays queryable until the namespace retention timer fires; explicit `DeleteWorkflowExecution` removes sooner [T2] | Event history per execution | **Workflow Id** (user-chosen, reusable) vs **Run Id** ("uniquely identifies a Workflow Execution even if it shares a Workflow Id") [T1] | Namespace retention: default 3 days, minimum 1 hour local or 1 day global; applies to executions that close after the change [T2]. Reuse policy: Allow Duplicate (default), Allow Duplicate Failed Only, Reject Duplicate "while a prior closed execution is still retained" [T1] | N: history is both state and audit |

### Distributed and replicated stores

| System | Delete semantics | History model | Incarnation id | Retention / hard erase | Audit separate from state? |
|---|---|---|---|---|---|
| Cassandra | "Cassandra treats a deletion as an insertion, and inserts a time-stamped deletion marker called a tombstone" [C1] | Last-write-wins cells with timestamps | None; write timestamp only | `gc_grace_seconds` default 10 days; a node down longer "its deleted data will be repaired back to the other nodes and reappear" (zombie) [C1] | N |
| CRDT sets (2P-Set, causal-length set) | 2P-Set: removal is permanent, "regardless of subsequent additions and removals" [CRDT1]. ∞P-Set / causal-length set: unbounded alternating add and remove, replicas converge to the longest alternating sequence [CRDT1] | Per-element counter, not a history | The counter is the incarnation | Metadata is a counter per element rather than a growing log [CRDT1; PaPoC'20 paper not fetchable] | N |
| cr-sqlite / Corrosion | cr-sqlite uses a causal-length set with a delete log consulted on merge [CRS1]; Corrosion docs only say it uses cr-sqlite [CO1] | Current state only ("Keeps no history") [CRS1] | Causal length (inferred from CLSet) | Tombstone GC policy not documented on fetched pages (gap) | N |
| Riak | Not researched (budget; no fetch attempted) | | | | |

### Orchestrators

| System | Delete semantics | History model | Incarnation id | Retention / hard erase | Audit separate from state? |
|---|---|---|---|---|---|
| Kubernetes | Delete with finalizers sets `deletionTimestamp`, returns 202, object "remains in a terminating state" until `finalizers` is empty; the field cannot be changed once set and finalizers can be removed but not added; "you can not resurrect this object" [K1]. Foreground cascading deletion adds a `foregroundDeletion` finalizer and holds the owner while dependents with `blockOwnerDeletion` are removed [K4] | Current object in etcd; revision history only for some kinds: Deployment keeps `revisionHistoryLimit` old ReplicaSets (default 10), "once an old ReplicaSet is deleted, you lose the ability to rollback" [K5]; `generation` is "a sequence number representing a specific generation of the desired state", conditions carry `observedGeneration` [K6] | **UID**: "Every object created over the whole lifetime of a Kubernetes cluster has a distinct UID ... to distinguish between historical occurrences of similar entities"; name reusable after delete [K2, K6] | Object disappears when finalizers clear; etcd compaction bounds old revisions [E1]; no hard-erase concept beyond that | **Y**: the audit log is a separate stream from the apiserver with stages and levels (`None`, `Metadata`, `Request`, `RequestResponse`), includes the requesting user, and logs nothing if no policy file is set [K3] |
| Nomad | `job stop` without `-purge` leaves the job "queryable" until the garbage collector purges it; `-purge` removes it immediately and needs more than `deregister-job` capability [N1] | `job_tracked_versions` default 6 historic versions [N2]; versions numbered from 0 [N3] | Job version integer; behaviour across purge and re-register not documented (gap) | `job_gc_threshold` 4 h in terminal state, `job_gc_interval` 5 m, `eval_gc_threshold` 1 h, `deployment_gc_threshold` 1 h [N2] | Enterprise audit logging not researched (gap) |

## Cross-cutting patterns

| # | Pattern | Systems that exhibit it | Sources | Confidence |
|---|---|---|---|---|
| P1 | **Delete is a recorded fact, erase is a separate act.** Ordinary delete appends a tombstone, marker, retraction or history row; true removal is a distinct, explicit, usually privileged step. | Datomic, S3, Kafka, Cassandra, Kurrent, SQL Server, Config, Key Vault, XTDB, Nomad, Git | D1, D2, S3-1, KF1, C1, KU2, MS1, AC2, AKV1, X1, N1, G1 | High |
| P2 | **State history and action audit are two surfaces.** State history answers what it was and when; audit answers who did what. Pairs: etcd + audit log, Config + CloudTrail, Asset Inventory + audit logs, Resource Graph changes + Activity Log. Event sourcing merges them only by making the log the record. | Kubernetes, AWS, GCP, Azure vs Datomic, event sourcing | K3, AC2, CT1, GA1, AZ1, ES2 | High |
| P3 | **A system-minted incarnation id, distinct from the user's name, stops history inheritance.** Names are reusable; the id is not. | Kubernetes UID, Temporal Run Id, etcd create_revision, S3 versionId, CRDT causal length | K2, K6, T1, E1, S3-1, CRDT1 | High |
| P4 | **A deletion that must release dependents stays visible as a pending state and holds the name.** The pending state is terminal for user edits, and completion is a controller action. | Kubernetes finalizers and foreground deletion, Key Vault deleted state, Temporal Reject Duplicate while retained | K1, K4, AKV1, T1 | High |
| P5 | **Tombstone retention must exceed the slowest reader or replica**, otherwise deletes are missed or data resurrects. | Kafka (consumer scan), Cassandra (repair interval), etcd (watch from compacted revision), CRDT 2P-Set permanence | KF1, C1, E1, CRDT1 | High |
| P6 | **All history is bounded; the bound is a named, configurable knob.** | Nomad 4 h/6 versions, Temporal 3 d, Kafka 24 h, Cassandra 10 d, Spanner 1 h to 7 d, GCP 35 d, CloudTrail 90 d, K8s 10 ReplicaSets, Git 2 weeks, CockroachDB `gc.ttlseconds` | N2, T2, KF1, C1, SP1, GA1, CT1, K5, G1, CR1 | High |
| P7 | **Hard erase and immutability are reconciled by excision, eviction, purge or crypto-shredding, each with stated costs.** Crypto-shredding moves the problem to key management and does not satisfy every legal reading. | Datomic, XTDB, Key Vault (two-step with separate permission), event sourcing | D2, X1, AKV1, ES2 | Medium-High (legal reading rests on practitioner sources only) |
| P8 | **Audit integrity is a feature of its own** (tamper evidence for the audit stream). | CloudTrail digest files with signed SHA-256 chains | CT2 | Medium (single system) |
| P9 | **Actor attribution can be absent and is recorded as such.** Azure records `Unspecified` and `System` explicitly rather than omitting the field. | Azure Resource Graph; Kubernetes audit has the requesting user only when the request is authenticated | AZ1, K3 | Medium |
| P10 | **Event sourcing is applied selectively.** Azure's guidance: use it where audit and reconstruction justify the cost and "traditional CRUD for ... application configuration". | Azure Architecture Center | ES2 | Medium (single official source) |

## Synthesis for Overdrive

### Facts about Overdrive taken from the requester's brief and the repository, not from the research

- Intent store: redb key/value, `workloads/<id>` plus sibling sub-keys, no revision history; GH #180 proposes revisions plus a `current` pointer with a monotonic generation. Observation store: one last-write-wins row per key, gossip-merged, no delete operation, no event history; GH #265 proposes durable operational events. There is no operator authentication yet (GH #81), so the actor of a delete cannot be recorded today.
- `.claude/rules/development.md` § "A convergent record cannot answer 'did it happen'" already holds that an event whose occurrence matters needs its own durable surface, with a bounded snapshot plus a monotone counter as the shape (ADR-0078). That is the same conclusion as P1 and P2.

### Options

| Decision | Option | Pattern borrowed | Trade-offs | Fit |
|---|---|---|---|---|
| **Delete in the intent store** | **I-A** Erase every key under the prefix at once; record nothing | Plain erase | Simplest; cannot show Deleting (D7), cannot refuse a same-id redeploy during reclaim (D8/E1), no record the delete happened. Contradicts P1 and P4 | Poor |
| | **I-B** Pending-delete marker key under the workload prefix (finalizer analog): written at delete acceptance, body and siblings stay until the node reports volume, addresses and allocations released, then the reconciler erases the prefix including the marker | K8s `deletionTimestamp` + finalizers [K1], Key Vault deleted state [AKV1] | Gives Deleting, refuses redeploy while pending, survives restart (convergent). The marker must be excluded from "is canonical record" scans by the structural classifier (`rust.md`). Needs a decision on whether the marker survives completion | Good |
| | **I-C** Tombstone persists after completion as a permanent delete record, plus incarnation counter | Kurrent hard delete [KU2], 2P-Set permanence [CRDT1] | Prevents id reuse in the soft sense but contradicts D8 ("after completion the id deploys as a first deploy"); permanent state growth | Poor for D8 |
| | **I-D** Adopt #180 revisions; delete = a terminal revision entry | Datomic retraction [D1], S3 delete marker [S3-1], Git commit [G1] | Strongest history; depends on an unbuilt feature, so it cannot be the first cut | Later; keep compatible |
| **Incarnation / same-id redeploy** | **N-A** Mint an incarnation id at submit (UID analog), store it in the intent body, stamp it on observation rows and reconciler Views, hydrate only rows whose incarnation equals the current one | K8s UID [K2, K6], Temporal Run Id [T1], etcd create_revision [E1] | No delete operation needed on the observation store; old rows become inert at once and can be garbage collected later by bounded retention. Cost: every row kind and View needs the field; a key that does not already embed the incarnation needs a rkyv envelope bump; need to confirm whether `AllocationId` already embeds one (not verified here) | Good |
| | **N-B** Add an observation-store delete (tombstone row) | Kafka tombstone [KF1], Cassandra tombstone [C1] | New trait surface; on a gossip-merged LWW store a plain tombstone needs a retention window longer than the slowest peer (P5) and a counter to allow re-creation (CRDT1). Single node today so the cost is deferred, not removed (#337) | Acceptable if the user prefers a delete surface |
| | **N-C** Wait for retention to expire before allowing a same-id deploy | Temporal Reject Duplicate [T1], Key Vault name reservation [AKV1] | Violates "a later deploy behaves as a first deploy" for as long as the window lasts | Poor |
| **Where audit and history live** | **A-A** Nothing beyond current state | | Loses occurrence of delete | Poor |
| | **A-B** Bounded deletion ledger as its own durable surface (workload id, incarnation id, accepted-at, completed-at, what was reclaimed, actor field), separate from the convergent rows | Config vs CloudTrail [AC2, CT1], K8s audit [K3], Azure `changes` [AZ1] | Matches P2 and the repo's own rule. Actor must be an explicit "unattributed" variant until #81, mirroring Azure's `Unspecified` [AZ1]. Overlaps with #265 (durable operational events); one mechanism should serve both | Good |
| | **A-C** Event-source the whole workload lifecycle | Event sourcing [F1, ES2] | Largest change; Azure guidance is to apply selectively [ES2] | Over-sized for this feature |
| **Retention and hard erase** | **R-A** Bounded count or age for the ledger; inert old-incarnation observation rows removed by the same sweep | Nomad GC thresholds [N2], Temporal retention [T2], K8s `revisionHistoryLimit` [K5] | Needs named knobs (each is a scope-limitation to track if hardcoded, per CLAUDE.md); a ledger entry that expires also loses audit value, so size to the use | Good |
| | **R-B** Crypto-shredding or excision | Datomic excision [D2], crypto-shredding [ES2] | No personal-data requirement is stated for Overdrive; the ledger would hold ids and timestamps. Not recommended unless a requirement appears | Not needed now |

### Recommendation (options, not a decision)

1. **Intent store: I-B**, with the marker removed at completion so a finished delete leaves no intent residue (D8), and the completed fact living in the ledger (A-B). I-D remains the later superset.
2. **Same-id redeploy: N-A** (incarnation scoping), because the observation store has no delete surface and is built for gossip merge; scoping by incarnation avoids inventing tombstone semantics that must then survive multi-node merge (P5, CRDT1). Row and View garbage collection stays with #320/#337, consistent with R4's recommendation to pick one mechanism jointly.
3. **Audit: A-B**, designed jointly with #265, with the actor recorded as an explicit unattributed value until #81, never omitted.
4. **Retention: R-A** with named bounds.

**Confidence: Medium.** The patterns (P1 to P6) are High confidence: each is supported by three or more independent official sources. The mapping to Overdrive is Medium because it depends on facts this research did not verify: how `AllocationId` is minted (whether an incarnation is already implicit), the exact observation-row key shapes, and whether #265's event design can host the ledger.

### Notes for DESIGN (not decisions)

- Check whether a new field on observation rows forces an rkyv envelope version bump (`development.md` § "rkyv schema evolution").
- N-A needs the incarnation id source to be injectable (`Entropy`) to stay DST-deterministic.
- A restart must be able to finish a delete from the marker alone (D11); this is the finalizer shape in [K1] where "the controller removes the relevant finalizers" after the work.

## Knowledge Gaps

| # | Gap | Searched | Effect on this document | Suggested follow-up |
|---|---|---|---|---|
| G1 | Apache Kafka's own compaction page returned only a redirect shell | kafka.apache.org/documentation (3 fetches) | Kafka rests on the Confluent design doc and a KIP search hit (KIP-534, not fetched) | Fetch the versioned doc page directly |
| G2 | Kurrent direct client page 404; server streams page used instead | docs.kurrent.io | Resolved with [KU2] | none |
| G3 | Causal-length paper (PaPoC 2020) not fetchable (ACM 403, mirror DNS failure) | dl.acm.org, munin.uit.no | CRDT row relies on the arXiv ∞P-Set abstract | Obtain the PDF |
| G4 | Corrosion and cr-sqlite tombstone growth or GC policy undocumented on fetched pages | superfly.github.io/corrosion, cr-sqlite README | Determines how costly N-B is on gossip | Read cr-sqlite source and Corrosion docs on `crsql_*` clock tables |
| G5 | Nomad job version behaviour across purge and re-register, and Enterprise audit logging | developer.hashicorp.com job stop/history/server config | Nomad "incarnation" cell is open | Read Nomad state store source |
| G6 | Terraform lineage and serial, and backend versioning | developer.hashicorp.com state page | IaC row is thin | Fetch the backend and state-file internals pages |
| G7 | Riak, MariaDB system versioning, XTDB 2.x official docs, QLDB history functions, Postgres: not researched or only via snippets | search only | XTDB and Kurrent-search rows are Low-Medium; others absent | Add if breadth beyond this set is needed |
| G8 | GCP Cloud Audit Logs and Azure Activity Log retention not fetched; Resource Graph change retention not on page | docs pages | P2 for GCP and Azure rests on the product split, not a stated pairing | Fetch the audit-log retention pages |
| G9 | No peer-reviewed source on crypto-shredding legal sufficiency; EDPB guidance not verified | web search | P7 legal reading is Medium | Check EDPB publications directly |
| G10 | Datomic transaction metadata (can a transaction carry an actor attribute) not verified from fetched pages | docs.datomic.com | P9 for Datomic is unverified | Fetch the transaction-metadata page |
| G11 | Overdrive-side facts (AllocationId minting, observation key shapes, #180/#265 designs) were taken from the brief, not read in the repository | not in scope | Mapping confidence is Medium | DESIGN reads the code |

## Conflicting Information

### Conflict 1: Does soft delete free the name?
**Position A**: Kurrent soft delete lets the stream be reopened and the name reused [KU2]. **Position B**: Key Vault soft delete reserves the name until retention ends or purge [AKV1]. **Assessment**: not a contradiction in facts but two designs. Kurrent's soft-deleted state is "empty and reusable"; Key Vault's is "pending, recoverable, name held". Overdrive's D8 matches the Key Vault shape while the delete is in progress and the Kurrent shape afterwards.

### Conflict 2: Kubernetes `generation` source
The Deployment page [K5] did not define `observedGeneration`; the API conventions document [K6] did. The page and convention doc are consistent; the Deployment fetch's first answer included unverified general knowledge, which was discarded in favour of the later quoted text.

## Recommendations for Further Research
1. Close G4 (cr-sqlite clock tables and tombstone GC) before choosing N-B; it is the single fact that most changes the cost of a delete surface on the observation store.
2. Read the repository for how `AllocationId` is minted, to see whether N-A is already partly in place.
3. Capture one primary-source description of an audit-integrity design (P8) if the ledger is to be tamper-evident; today there is only CloudTrail.

## Source Analysis

| Source | Domain | Reputation | Type | Accessed | Cross-verified |
|---|---|---|---|---|---|
| Finalizers, names/UID, audit, garbage collection, deployment | kubernetes.io | High | official | 2026-12-06 | Y (K1 with K4, K6) |
| Kubernetes API conventions | github.com/kubernetes/community | Medium-High | official repo | 2026-12-06 | Y (with K2) |
| etcd API | etcd.io | High | official | 2026-12-06 | N |
| Confluent log compaction design | docs.confluent.io | High (vendor of Kafka) | official | 2026-12-06 | P (search hits from forum, KIP) |
| Datomic data model, excision | docs.datomic.com | High | official | 2026-12-06 | N |
| Kurrent server streams; search snippets | docs.kurrent.io | High | official | 2026-12-06 | Y (page + snippets agree) |
| Fowler Event Sourcing | martinfowler.com | Medium-High | industry | 2026-12-06 | Y (with ES2) |
| Azure event sourcing; Key Vault; temporal tables; Resource Graph | learn.microsoft.com | High | official | 2026-12-06 | Y (ES2 with F1) |
| AWS Config, CloudTrail, S3 | docs.aws.amazon.com | High | official | 2026-12-06 | Y (Config with CloudTrail) |
| GCP Asset Inventory; Spanner | docs.cloud.google.com | High | official | 2026-12-06 | N |
| CockroachDB storage layer | docs.cockroachlabs.com | High | official | 2026-12-06 | N |
| Temporal workflow id/run id; retention | docs.temporal.io | High | official | 2026-12-06 | N |
| Nomad job stop/history/server | developer.hashicorp.com | High | official | 2026-12-06 | N |
| Terraform state | developer.hashicorp.com | High | official | 2026-12-06 | N |
| Cassandra tombstones | cassandra.apache.org | High | official | 2026-12-06 | N |
| git-gc | git-scm.com | High | official | 2026-12-06 | N |
| ∞P-Set / causal length | arxiv.org | High | academic | 2026-12-06 | P (links to PaPoC paper) |
| cr-sqlite README; Corrosion docs | github.com; superfly.github.io | Medium-High; Medium (not on trusted list, used for gap only) | technical | 2026-12-06 | N |
| QLDB shutdown | infoq.com | Medium-High | industry | search snippet | N |
| XTDB; crypto-shredding blogs | xtdb docs/discuss; verraes.net; dev.to | Medium or lower | community | search snippets | Used only as flagged Low-Medium |

Reputation: High about 80 percent, Medium-high about 15 percent, medium or lower about 5 percent (flagged). Average about 0.95.

## Full Citations

[K1] Kubernetes. "Finalizers". https://kubernetes.io/docs/concepts/overview/working-with-objects/finalizers/. Accessed 2026-12-06.
[K2] Kubernetes. "Object Names and IDs". https://kubernetes.io/docs/concepts/overview/working-with-objects/names/. Accessed 2026-12-06.
[K3] Kubernetes. "Auditing". https://kubernetes.io/docs/tasks/debug/debug-cluster/audit/. Accessed 2026-12-06.
[K4] Kubernetes. "Garbage Collection". https://kubernetes.io/docs/concepts/architecture/garbage-collection/. Accessed 2026-12-06.
[K5] Kubernetes. "Deployments" (revisionHistoryLimit). https://kubernetes.io/docs/concepts/workloads/controllers/deployment/. Accessed 2026-12-06.
[K6] Kubernetes community. "API conventions". https://github.com/kubernetes/community/blob/master/contributors/devel/sig-architecture/api-conventions.md. Accessed 2026-12-06.
[E1] etcd. "etcd API" (v3.5). https://etcd.io/docs/v3.5/learning/api/. Accessed 2026-12-06.
[KF1] Confluent. "Log Compaction". https://docs.confluent.io/kafka/design/log_compaction.html. Accessed 2026-12-06.
[D1] Datomic. "Data model". https://docs.datomic.com/whatis/data-model.html. Accessed 2026-12-06.
[D2] Datomic. "Excision". https://docs.datomic.com/reference/excision.html. Accessed 2026-12-06.
[KU2] Kurrent. "Event streams" (v25.0). https://docs.kurrent.io/server/v25.0/features/streams. Accessed 2026-12-06. [KU1: search snippets of docs.kurrent.io delete-stream pages.]
[F1] Fowler, M. "Event Sourcing". https://martinfowler.com/eaaDev/EventSourcing.html. Accessed 2026-12-06.
[ES2] Microsoft. "Event Sourcing pattern". https://learn.microsoft.com/en-us/azure/architecture/patterns/event-sourcing. Accessed 2026-12-06.
[MS1] Microsoft. "Temporal tables". https://learn.microsoft.com/en-us/sql/relational-databases/tables/temporal-tables. Accessed 2026-12-06.
[AKV1] Microsoft. "Azure Key Vault soft-delete". https://learn.microsoft.com/en-us/azure/key-vault/general/soft-delete-overview. Accessed 2026-12-06.
[AZ1] Microsoft. "Get resource changes" (Azure Resource Graph). https://learn.microsoft.com/en-us/azure/governance/resource-graph/how-to/get-resource-changes. Accessed 2026-12-06.
[AC1/AC2] AWS. "What is AWS Config" and "AWS Config terminology and concepts". https://docs.aws.amazon.com/config/latest/developerguide/WhatIsConfig.html ; .../config-concepts.html. Accessed 2026-12-06.
[CT1] AWS. "What is AWS CloudTrail". https://docs.aws.amazon.com/awscloudtrail/latest/userguide/cloudtrail-user-guide.html. Accessed 2026-12-06.
[CT2] AWS. "Validating CloudTrail log file integrity". https://docs.aws.amazon.com/awscloudtrail/latest/userguide/cloudtrail-log-file-validation-intro.html. Accessed 2026-12-06.
[S3-1] AWS. "Working with delete markers". https://docs.aws.amazon.com/AmazonS3/latest/userguide/DeleteMarker.html. Accessed 2026-12-06.
[GA1] Google Cloud. "Cloud Asset Inventory overview". https://docs.cloud.google.com/asset-inventory/docs/overview. Accessed 2026-12-06.
[SP1] Google Cloud. "Spanner point-in-time recovery". https://docs.cloud.google.com/spanner/docs/pitr. Accessed 2026-12-06.
[CR1] Cockroach Labs. "Storage layer". https://docs.cockroachlabs.com/docs/stable/architecture/storage-layer. Accessed 2026-12-06.
[T1] Temporal. "Workflow Id and Run Id". https://docs.temporal.io/workflow-execution/workflowid-runid. Accessed 2026-12-06.
[T2] Temporal. "Temporal Service" (retention period). https://docs.temporal.io/temporal-service/temporal-server. Accessed 2026-12-06.
[N1] HashiCorp. "nomad job stop". https://developer.hashicorp.com/nomad/docs/commands/job/stop. Accessed 2026-12-06.
[N2] HashiCorp. "Nomad server configuration". https://developer.hashicorp.com/nomad/docs/configuration/server. Accessed 2026-12-06.
[N3] HashiCorp. "nomad job history". https://developer.hashicorp.com/nomad/docs/commands/job/history. Accessed 2026-12-06.
[TF1] HashiCorp. "Terraform state". https://developer.hashicorp.com/terraform/language/state. Accessed 2026-12-06.
[C1] Apache Cassandra. "Tombstones". https://cassandra.apache.org/doc/latest/cassandra/managing/operating/compaction/tombstones.html. Accessed 2026-12-06.
[G1] Git. "git-gc". https://git-scm.com/docs/git-gc. Accessed 2026-12-06.
[CRDT1] Yu, W. "State-Based ∞P-Set Conflict-Free Replicated Data Type". arXiv:2304.01929. https://arxiv.org/abs/2304.01929. Accessed 2026-12-06. Related: Yu, W. and Rostad, S. "A Low-Cost Set CRDT Based on Causal Lengths". PaPoC 2020. DOI 10.1145/3380787.3393678 (not fetched).
[CRS1] vlcn-io. "cr-sqlite". https://github.com/vlcn-io/cr-sqlite. Accessed 2026-12-06.
[CO1] Fly.io. "Corrosion". https://superfly.github.io/corrosion/. Accessed 2026-12-06.
[Q1] InfoQ. "AWS to shut down QLDB". https://www.infoq.com/news/2024/07/aws-kill-qldb. Search snippet, accessed 2026-12-06.
[X1] XTDB documentation and community posts (search snippets). v1-docs.xtdb.com/concepts/bitemporality. Accessed 2026-12-06.

## Research Metadata
Examined: about 45 fetches/searches | Cited: 33 | Cross-refs: 10 patterns, 8 with 3+ sources | Confidence: High 60 percent, Medium 30 percent, Low 10 percent (XTDB, Kurrent snippets, Corrosion, Nomad cross-purge) | Output: docs/research/architecture/state-history-deletion-audit-comprehensive-research.md
