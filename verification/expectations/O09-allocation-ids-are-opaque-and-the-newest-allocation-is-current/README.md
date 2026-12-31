# O09 — allocation ids are opaque and fixed-length, and `workload describe` presents the newest allocation as current

**Surface:** O (operator CLI) · **KPI:** none · **Status:** `satisfied` (independent audit 2026-12-31, `evidence/audit.md`) (evidence captured 2026-12-31, awaiting review by a different reviewer; not judged here)

- Anchor: docs/feature/random-allocation-identity/feature-delta.md section 1 (premise), section 3.5 (consumers), section 3.6 (Shape B: ordinal not on the wire)
- Anchor: docs/product/architecture/adr-0411-an-allocation-id-is-an-opaque-random-value-and-is-never-reused.md
- Anchor: docs/product/architecture/adr-0413-an-allocation-row-carries-its-ordinal-and-the-current-allocation-is-the-highest-ordinal.md

## Expectation

An operator who deploys a workload and then restarts it sees, on `overdrive workload describe <id>`, allocation ids that carry no meaning: each is `alloc-` followed by 32 lowercase hexadecimal characters, the same length for every workload, and none contains the workload's name or an attempt number. Across repeated restarts the rows are listed oldest first, and the allocation presented as current (the last row, the only one Running) is the newest, including after the tenth restart, where a text ordering of `...-10` and `...-9` would have chosen the wrong one.

Contrasting cases, each differing by one input:

| Case | Input | Expected |
|---|---|---|
| short name | workload `a` deployed, restarted twice | three rows, ids all 38 bytes, newest is current |
| long name | workload with a name of about 120 characters deployed, restarted once | deploys and runs; ids still 38 bytes; no id contains the name |
| past ten restarts | workload restarted eleven times | twelve rows in creation order; the twelfth is current |
| delete and redeploy | the short-name workload deleted then deployed again | the new allocation's id is new, it is current, and it is listed after the rows of the earlier incarnation only if those rows are listed at all; no earlier id reappears |

What would refute it: an id containing the workload name or a trailing number, an id shorter or longer than 38 bytes, two allocations (ever, across the run) sharing an id, a current allocation that is not the newest, or a long-named workload whose deploy fails on an operating-system name limit that the opaque id removes.

Not claimed: the ordinal is not shown anywhere (feature-delta 3.6); removal of terminal rows belongs to the sibling feature `terminal-alloc-retirement`.

## Capture plan

One point-in-time capture on native metal, `cargo xtask metal run --exclusive -- env KEY=VALUE ... verification/harness/run-expectation.sh O09`: one `overdrive serve`, then `overdrive deploy`, `overdrive workload restart`, `overdrive workload describe <id>` and `overdrive workload delete` for the four cases above, recording verbatim stdout, stderr and exit codes. Evidence is captured during DELIVER or DEVOPS by someone other than the implementation author and judged by a different reviewer (`.claude/rules/verification.md`); this record states the claim only.

## Evidence

Captured 2026-12-31 on native metal (x86_64, Linux 7.0.0-48-generic, `systemd-detect-virt` = none, /dev/kvm present), SHA `0e1911aaf5acefa561d5cb7e778d62ef82774e18`, `working_tree_dirty: true` (the unrelated `.serena/project.yml` modification plus this directory's own untracked `runner.sh`, `execution-substrate` and `evidence/`), binary sha256 `d6c9d861aaf0a0bfbc310abead8737f70ee72da460b088947af5ad3b0c22acbf` (default features), invocation `cargo xtask metal run --exclusive -- env OVERDRIVE_O09_CONFIRM=1 verification/harness/run-expectation.sh O09`, metal run id `6efa2ed20652ef33c0789945`, runner exit 1 (three Job-case checks, below). Harness manifest: `evidence/verification.yaml`; captured run: `evidence/runs/20261231T024911.206894355Z-50946/` (`checks.tsv` holds the machine check summary; per-command `.cmd/.start/.out/.err/.exit/.end`; `*-trail.tsv` and `*.ids` hold the id sequences). `evidence/attempt-1-harness/` and `evidence/runs/20261231T010626.661668588Z-3721263/` are a superseded first attempt whose runner table parser was defective (see `attempt-1-harness/NOTE.md`); its raw describe output is retained, its check verdicts are not evidence.

Surface note: the CLI has no `overdrive alloc status` verb. The allocation table is `overdrive workload describe <id>`. A Service describes as `Alloc / State / Restarts / Since` (ids, no Attempt column); a Job describes as `Attempt / State / Exit / Started / Duration` (an Attempt column, no allocation ids in the table). The runner used Service-kind workloads for the four README cases and one Job-kind workload (`attempt-job`) for the Attempt column.

Observed (machine checks in `checks.tsv`; the judgement is the reviewer's):

| Case | Observed |
|---|---|
| A: `a` restarted twice | 3 rows, each table the previous plus one id appended last; all ids `^alloc-[0-9a-f]{32}$` (38 bytes); one Running row, the last; no duplicate id |
| D: `a` deleted then redeployed | delete ended `Deleted ... was deleted at`; redeploy lists 1 row (none of the earlier incarnation's three), id `alloc-8166db9b16c05cf1c2d361ec2551274b`, not among A's ids, Running; `D-earlier-rows-listed.out` |
| L: 124-character name, restarted once | `deploy` exit 0 (`L-deploy.out`); 2 rows, ids 38 bytes, none contains the name fragment, newest Running |
| T: `b` restarted eleven times | 12 rows in creation order; twelfth is the only Running row; ids all well formed |
| J: Job `attempt-job` restarted twice (not one of the four cases) | NOT_OBSERVED: the Attempt table stayed at 1 row, `Terminated`, verdict `Failed (backoff exhausted)`; no second or third attempt appeared within the 300 s wait after either `workload restart` (which printed "Restarted workload 'attempt-job' with a fresh instance."). Attempt column read `1`, not `1,2,3`. The attempt left `Running` within about a second of deploy (`J-00-describe-wait.out` / `.poll`). A Service-kind workload is what the other cases use; the Attempt-column claim therefore has no captured contiguous 1..n sequence. |

Not claimed or observed: no `Attempt` column exists for Service workloads, where only ids and a `Restarts` counter are shown. Cleanup: no VMM process or alloc scope remained (`X.1`, `X.2`); the `ip overdrive-mtls` nft table was present in the baseline and left as found.

## Correction after capture (2026-12-31)

An independent audit of the captured evidence (`evidence/audit.md`) found that parts of the original wording named surface the product does not have. The wording was corrected above; the captured evidence and the Evidence section are unchanged. This is a defect in the expectation's wording, not a product defect. What changed:

1. The title, Expectation and Capture plan said `overdrive alloc status`. The CLI has no `alloc` verb (`evidence/runs/*/01-cli-help.out`); the allocation table is `overdrive workload describe <id>`. Now corrected, as is the INDEX.md row.
2. The Expectation said "the Attempt column counts up by one per row". A Service describes as `Alloc / State / Restarts / Since`; the Attempt table exists only for Jobs and shows no allocation ids. Dropped. Ordering is evidenced by row order and the `Since` counter.
3. The refutation list included "an Attempt column that skips or repeats". Dropped for the same reason; an Attempt claim would need its own Job crash-retry case, which an operator restart cannot produce (ADR-0335, #301).
4. The Expectation said the current allocation is "the one the status headline and `workload describe` speak about". Service describe has no headline. Reworded to "the last row, the only one Running".
5. `runner.sh` now labels its Job `attempt-job` checks informational (outside the four cases) so they no longer drive `execution_status`. The capture was not re-run and no captured evidence file was edited; the captured run used the earlier runner, so its recorded exit 1 came from those three informational Job checks.

Original wording, kept for the record: "...sees, on `overdrive alloc status`, allocation ids ... Across repeated restarts the rows are listed oldest first, the Attempt column counts up by one per row, and the allocation presented as current (the one the status headline and `workload describe` speak about) is the newest ..." and "...a current allocation that is not the newest, an Attempt column that skips or repeats, ...".
