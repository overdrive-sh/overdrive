# Upstream changes — nested-virtualization-for-vm-workloads (DESIGN to DISCUSS)

Two sets, both 2026-11-29. The DISCUSS text is reworded or extended in place; the superseded wording is quoted here and in CA-1 / CA-4 / CA-5 / CA-6 of the feature-delta.

## Set 1 — rulings ND-2 and ND-3 (reject at admission)

| Item | Superseded wording | New wording |
|---|---|---|
| US-NV-3 title | "An opted-in deploy on a node that cannot nest fails with a named cause" | "An opted-in deploy on a node that does not offer nesting is refused with a named cause" |
| US-NV-3 After | "`overdrive workload describe nested-probe` → sees a failed allocation whose reason names that the node cannot provide nested virtualization, never `Running`" | "`overdrive deploy nested-probe.toml` fails with a named cause, no workload is created, and `overdrive workload describe nested-probe` reports it unknown" |
| AC-8 | "On a node that cannot provide nested virtualization, an opted-in workload does not reach Running, and `workload describe` names the cause." | "On a node whose configuration does not declare nested virtualization, `overdrive deploy` of an opted-in workload is refused at deploy time and the error names the cause." |
| AC-9 | unchanged in meaning | "Workloads that did not opt in are unaffected on that node." |
| AC-10 | "No guest is started that was asked to nest and cannot." | "A refused deploy writes no intent and starts no guest." |
| K-NV-4 | "0 allocations reach Running; cause named in `describe`" | "0 intents written and 0 allocations; cause named in the deploy error" |
| Slice 03 | incapable node is a Lima VM or an image with `nested` off; observed through `describe` | refusing state is the default node configuration (no declaration); observed in the deploy error |
| CA-1 fixture | a guest whose `kvm_amd` is loaded with `nested=0` | a node configuration that does not declare nested virtualization |

Why: the node configuration, not a kernel probe, declares the node's nested support (ADR-0365), and admission, not launch, enforces it for new deploys (ADR-0366).

## Set 2 — rulings ND-9 (node file, #327 folded in as slice 0) and ND-8 (withdrawn declaration)

| Item | Before | After |
|---|---|---|
| Slices | 4 (01 to 04) | 5: new `slices/slice-00-serve-loads-the-node-configuration.md`; slice 01 depends on it |
| Stories | US-NV-1 to US-NV-4 | new US-NV-0 (AC-16 to AC-18): `serve` loads the node file and a malformed section refuses boot naming the section |
| US-NV-3 | refusal at deploy only (AC-8 to AC-10) | adds a restart scenario and AC-19: an admitted opted-in workload does not launch after a restart that withdrew the declaration; `workload describe` names the cause |
| Declaration surface (revision of the same day) | "`overdrive serve --nested-virtualization` (a boolean flag; absent is `NotOffered`)" | `[node] nested_virtualization = true\|false` in the node configuration file named by `serve --node-config` (ADR-0370); no flag |
| Story map, prioritization, KPIs, DoD, driving ports | four slices; no loader | slice 00 first; K-NV-0 added, K-NV-4 widened; DoD includes closing GH #327; `serve` reads the file |
| Scope assessment | PASS (borderline), 4 stories, 6 to 8 days | PASS (borderline), 5 stories, 8 to 10 days; slice 00 could ship alone as #327, so a split is possible; none proposed |
| Slice 03 | observed in the deploy error | observed in the deploy error and, after a restart, in `describe` |

Why: the declaration needs a production surface, and the node TOML the earlier ADRs define is not read by `serve` (GH #327); the opt-in is persisted intent, so a restart can change what the node offers after admission.
AC-1 to AC-7 and AC-11 to AC-15 are unchanged. D-8 and AC-4 (the image states nested enabled) are carried by ADR-0068 § 8, which adds that the image ships the node file with the declaration.
