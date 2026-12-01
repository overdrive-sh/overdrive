# Evolution — nested-virtualization-for-vm-workloads (GH #347, closes GH #327)

**Finalized:** 2026-12-01. **Feature slug:** `nested-virtualization-for-vm-workloads`.
**Decision records:** ADR-0364, 0365, 0366, 0368, 0370, 0371; ADR-0068 § 8; amendments to ADR-0025 and ADR-0218 (all accepted by the user, 2026-11-29).
**Waves run:** DISCUSS → DESIGN → DISTILL → DELIVER → FINALIZE (spikes V-1 to V-4 ran during DESIGN).
**Feature history (kept in place):** `docs/feature/nested-virtualization-for-vm-workloads/`.

---

## 1. What this is

A VM workload can now run its own VMs. A development box inside a microVM needs a working `/dev/kvm`, and a guest has none unless the VMM is asked for nesting. The feature makes nesting a **per-workload opt-in that the node must also offer**, and refuses the mismatch at the cheapest point (admission), with a second refusal at launch for the one case admission cannot see (a restart that withdrew the declaration).

Issue #327 (`overdrive serve` does not load the node configuration file) was folded in as slice 0 (ruling ND-9), because the node's declaration has to live in that file.

### What shipped

| Component | Disposition |
|---|---|
| `[vm] nested_virtualization` (bool, default `false`) in the workload spec, persisted as intent through the `VmV3` envelope bump; the launcher renders it only as `--cpus boot=N,nested=on`. The guest kernel and its `/dev/kvm` are the workload's. | **NEW** (ADR-0364) |
| The node declares whether it offers nesting: `[node] nested_virtualization` in the node configuration file is the single source. No new `Vmm` port method, no CPUID probe. | **NEW** (ADR-0365) |
| `overdrive serve --node-config <path>` loads the node file (no default path) and applies `[node]`, `[dataplane]` and `[vsock]` through their parsers. The file replaces the `--vsock` argument. A malformed section refuses boot and the refusal names the section and key. **Closes #327.** | **NEW** (ADR-0370; ADR-0218 amended) |
| `[node] id` drives the node id. One resolved value, default `local`, replacing the hard-coded `NodeId::new("local")`, so `AppState.node_id`, the SVID and shim writers, the observation rows and the node-health row all use it. | **CHANGED** (ADR-0370; ADR-0025 amended) |
| Admission refuses an opted-in deploy with HTTP 409 when the node does not declare nesting, before any intent is written (gate G-1). | **NEW** (ADR-0366) |
| An admitted opted-in workload does not launch after a restart that withdrew the declaration; the allocation fails with a named cause, `VmNestedNotOffered` (gate G-2). | **NEW** (ADR-0371) |
| The metal runner forwards the run's execution class to the remote preflight, and the preflight classifies the host's substrate (`native` or `virtualized`) for ordinary runs, recording it. Exclusive runs (EDD captures, benchmarks, maintenance) stay native-only. The rules text states a nested run is iteration signal, never delivery evidence. | **CHANGED** (ADR-0368) |
| The test kit's nested shim is replaced by the production flag: the kit's guests opt in through the same `[vm]` field and node declaration production uses. | **CHANGED** |
| The appliance image runs KVM with `nested` on (never sets `nested=0`) and ships the node file with the declaration and the `serve` flag, so the kernel and the declaration cannot disagree on an Overdrive node. | **DESIGN CONTRACT** (ADR-0068 § 8) |

Operator-facing documentation and the blog post are listed in § 4.

---

## 2. Decisions

| ID | Decision | Record |
|---|---|---|
| ND-1, ND-6 | `[vm] nested_virtualization`, default off; rendered only as `nested=on`; the guest kernel's KVM is the workload's. | [ADR-0364](../product/architecture/adr-0364-a-vm-workload-opts-in-to-nested-virtualization-per-workload-default-off.md) |
| ND-2 | The node configuration declares whether the node offers nesting. The user rejected a new `Vmm` port method probing `KVM_GET_SUPPORTED_CPUID`: the node configuration itself is the source. | [ADR-0365](../product/architecture/adr-0365-a-nodes-configuration-declares-whether-it-offers-nested-virtualization.md) |
| ND-3 | An opted-in deploy is refused at admission (409) when the node does not declare nesting. The user rejected a `VmDriver::start` refusal as the only mechanism. | [ADR-0366](../product/architecture/adr-0366-a-deploy-asking-for-nested-virtualization-is-refused-at-admission-when-the-node-does-not-offer-it.md) |
| ND-4 | The image runs KVM with `nested` on and ships the node declaration. | [ADR-0068 § 8](../product/architecture/adr-0068-pinned-appliance-kernel-floor.md) |
| ND-5 | The metal runner admits a virtualized host for ordinary runs and records the substrate; exclusive runs stay native. | [ADR-0368](../product/architecture/adr-0368-the-metal-runner-admits-a-virtualized-host-for-ordinary-runs-and-records-the-substrate.md) |
| ND-8 | A withdrawn declaration refuses the launch of admitted opted-in workloads at the next node start (the config is read at boot). | [ADR-0371](../product/architecture/adr-0371-an-opted-in-launch-is-refused-when-the-node-configuration-no-longer-declares-nested-virtualization.md) |
| ND-9, ND-10 | `serve` loads the node file named by `--node-config`, with no serve flag for the declaration; `[node] id` is the node's id. | [ADR-0370](../product/architecture/adr-0370-overdrive-serve-loads-the-node-configuration-file.md) |
| amendment | `serve` reads `[node]` from the node file; the node id is no longer hard-coded. | [ADR-0025](../product/architecture/adr-0025-single-node-startup-wiring.md) (amended) |
| amendment | The node-configuration file section deferred there is delivered by ADR-0370. | [ADR-0218](../product/architecture/adr-0218-the-node-global-host-vsock-listener-ports-are-node-configuration.md) (amended) |

Other user rulings (DISCUSS and DISTILL):

- **O-1** nested runs are not delivery evidence. **P-1** Intel is untested (acceptance evidence is AMD EPYC only; the operator docs state the limit). **P-2** x86_64 only, recorded on #302. **P-4** confidential computing vs nesting, recorded on #346. **P-7** one nesting level is a property of the mechanism, not a limitation.
- **B-1 (DISTILL, option a):** the inner-microVM-boot half of AC-4 was dropped; AC-4 is the probe half (create-VM through the API), covered by the walking-skeleton test and E18, with V-4 showing L1 to L3 boots work.
- **L-6:** `ServeHandle::vsock_ports()` is the pinned accessor that observes the bound listener ports.

**Spikes (all held, kernel `7.0.0-38-generic`, AMD EPYC 8024P, Cloud Hypervisor v56.0.0 fork `35ef6fe7e`):** V-1 `nested=on` through the production launch path WORKS; V-2/V-3 a node learns nesting from its KVM (H1) and `nested=on` on a non-nesting host is accepted with no guest `svm` (H2) both WORK; V-4 depth L0 to L3 WORKS. Findings: `docs/feature/nested-virtualization-for-vm-workloads/spike/findings-nested-{launch,fact,depth}.md`.

---

## 3. Delivery — 13 steps in four slices

| Step | Slice | Commit |
|---|---|---|
| 01-01 | Parse the `[node]` section including the nested declaration | `68a89f869` |
| 01-02 | Parse the `[vsock]` section into the listener port configuration | `14b85154b` |
| 01-03 | Loader reads the node file and applies its sections | `4ba02297b` |
| 01-04 | Loader refusals name the section and the key | `5497f8090` |
| 01-05 | `serve` loads `--node-config`; the file replaces the vsock argument | `7d729d2b5` |
| 01-06 | The node id is one resolved value, default `local` | `0490b6c2a` |
| 02-01 | Spec opt-in field and the `VmV3` version bump | `bff688dfa` |
| 02-02 | Walking skeleton: the launcher renders `nested=on` and the guest creates a VM | `a3f6939ed` |
| 03-01 | Gate G-1: admission refuses an opted-in deploy with 409 | `7b4dcb784` |
| 03-02 | Gate G-2: launch refuses a withdrawn declaration with a named cause | `046a014e1` |
| 04-01 | The runner forwards the execution class to the remote preflight | `b19c47da6` |
| 04-02 | The preflight classifies the substrate for ordinary runs | `ad35200c1` |
| 04-03 | The rules text states nested runs are iteration signal, not evidence | `9ba144e0f` |

Review-fix commits: `f25e34db9` and `492b34561` (slice 0, with the ADR-0218 alignment), `24d54e216` (slice 1), `0a00f0092` (slice 3), `e6ddb5324` (slice 4). DES log commits: `d70d0bdc5`, `3ad0f5950`, `cb758f85c`. E18 capture: `651af980a`. Operator docs and blog: `09ea8cabc`.

Things the execution log records beyond the happy path:

- **02-01** first GREEN failed: the frozen `V1`/`V2` golden fixtures and the `vm_volume_spec` discriminant assertion broke under the `VmV3` bump. It was blocked pending a ruling, then re-run GREEN and committed.
- **02-02** was blocked once: the workload guest kernel had no KVM modules loaded, so `/dev/kvm` could not be opened. This was a fixture gap, escalated with nothing committed; the step then went GREEN and committed.
- **04-02** first GREEN failed: the `qualification.rs` `preflight()` helper leaked an ambient `OVERDRIVE_METAL_EXECUTION_CLASS=ordinary`. Blocked on an acceptance-designer fix, then GREEN and committed.

---

## 4. Quality gates

- **Roadmap and DES:** 13 steps, all DONE, with complete RED, GREEN and COMMIT traces. `des-verify-integrity` passed.
- **Reviews:** an adversarial and a subtractive review after every slice, before the next slice started (findings fixed in the review-fix commits above).
- **Post-merge gate:** 5670 of 5675 passed. The 5 failures:
  - 3 load-sensitive integration oracles (flakes), fixed in `815cb6787`;
  - 1 pre-existing `cloexec-lint` failure (see § 7);
  - 1 pre-existing vm-lifecycle conformance spec bug, fixed in `815cb6787`.
- **Mutation testing:** disabled for this project (CLAUDE.md § "Mutation Testing Strategy"); no mutation gate ran.
- **E18:** [`verification/expectations/E18-opted-in-vm-guest-creates-a-vm-and-a-plain-guest-has-no-virtualization/`](../../verification/expectations/E18-opted-in-vm-guest-creates-a-vm-and-a-plain-guest-has-no-virtualization/README.md). Captured 2026-11-30 on native metal at SHA `815cb678`; status **satisfied** after independent (different-fox) review, 2026-11-30. It claims that an opted-in guest creates a VM and that a plain guest on the same node has no `vmx`/`svm`. It does not claim the inner boot (ruling B-1).

---

## 5. Finalization gate results (`.claude/rules/finalize.md`)

**Documentation (`website/content/docs/`):**

- `website/content/docs/concepts/nested-virtualization.mdx` (new)
- `website/content/docs/how-to/run-vms-inside-a-vm-workload.mdx` (new)
- `website/content/docs/reference/node-configuration.mdx` (new)
- `website/content/docs/reference/workload-spec.mdx`, `reference/cli.mdx`, `concepts/microvms.mdx`, `how-to/deploy-a-workload.mdx`, `how-to/run-verification-on-metal.mdx`, `how-to/write-and-run-a-benchmark.mdx`, `concepts/benchmark-methodology.mdx` (updated), plus the three `meta.json` navigation files.

**Blog:** `website/content/blog/vms-that-run-vms.mdx`.

**Validation:**

- `typecheck`, `lint` and `build`: pass.
- `test:blog` and `test:mcp`: fail on a pre-existing search-ranking assertion that also fails on a clean checkout. Not caused by this change.

**Reviewer verdict (docs and blog):** approved after three rounds by an independent `nw-documentarist-reviewer`. Round 1 and 2 findings (the `[vsock]` refusal cases, requirements stated as fact, process vocabulary, tense, the #393 citation) were all applied; the round 3 residuals (one unsupported clause, one repeated sentence, "expectation runs") were applied before commit. Reviewer output is ephemeral, per the project's review discipline.

**E18 status:** satisfied (§ 4).

---

## 6. Issues

- **To close (delivered scope verified by the orchestrator at close time):** #347 (nested virtualization for VM workloads, including the `kvm-tests` probe) and #327 (`overdrive serve` loads the node configuration file).
- **Created during the feature:** #389 (place VM workloads by each node's declared nesting support in a multi-node cluster; scope limitation P-3), #390 (a policy for which workloads or tenants may opt in; S-3), #392 (benchmark families that launch VMs can run in a nested guest), #393 (detect node CPU and memory capacity at boot instead of hard-coding 4 cores / 8 GiB).
- **Comments posted:** #302 (x86_64 only; aarch64 microVM launch), #346 (confidential computing vs nesting).

---

## 7. Follow-ups surfaced (not part of this feature)

| Item | Status |
|---|---|
| **Guest-network activation spin.** A network activation attempt can spin. | Proposed design: [ADR-0380](../product/architecture/adr-0380-a-guest-network-activation-attempt-ends-on-readiness-vmm-exit-supersession-or-a-deadline.md), feature `docs/feature/guest-network-activation-bound`. Proposed only; not implemented. |
| **Quint liveness fairness rule.** Fairness may be assumed only on Overdrive's own actions, never on guest actions. | Rule added to `.claude/rules/design.md` (`82b5bcafe`); specs corrected across every subsystem in `703f5cff5` (and `4b29ac595` for guest-flow-owner). |
| Defect exposed by that rule: **reconciler dispatch has no timeout.** | Surfaced; no issue number is recorded here. A tracking issue needs user approval (CLAUDE.md § "Deferrals"). |
| Defect exposed by that rule: **the guest-report wait has no bound after workload exit.** | Surfaced; no issue number recorded, same condition. ADR-0380 addresses the activation side only. |
| **Pre-existing `cloexec-lint` failure** at `crates/overdrive-host/src/vmm/launch_clone.rs:570-572`. | Present before this feature; fails the post-merge gate; not fixed here. |
| **Possible `audit_shared` window** and the **Eof/Reset race.** | Both unconfirmed hypotheses; nothing reproduced. |

---

## 8. Metal cleanup

On 2026-12-01 the workspace's remote checkout build output (`target/`, 114 GB) was removed from the metal box; the checkout source is kept because this workspace continues with follow-up work. Evidence the record needs (E18, the Quint evidence, the spike captures) was pulled back and committed before the removal. Earlier in the feature, with the user's approval, stale `target/` caches of ten checkouts untouched since before 2026-11-20 were also removed to free shared disk.

---

## 9. Evidence pointers

- Feature history: `docs/feature/nested-virtualization-for-vm-workloads/` (`feature-delta.md`, `deliver/roadmap.json`, `deliver/execution-log.json`, `slices/`, `spike/`).
- Spike raw evidence: `spike/evidence-nested-launch-run.log`, `spike/evidence-nested-depth-run.log`; probes under `spike-scratch/nested-vm/`.
- Verification: `verification/expectations/E18-opted-in-vm-guest-creates-a-vm-and-a-plain-guest-has-no-virtualization/` (`evidence/`, `verification.yaml`).
- Architecture summary: `docs/product/architecture/brief.md` § "Nested virtualization for VM workloads extension (GH #347)".
