# O09 — allocation ids are opaque and fixed-length, and `alloc status` presents the newest allocation as current

**Surface:** O (operator CLI) · **KPI:** none · **Status:** `pending`

- Anchor: docs/feature/random-allocation-identity/feature-delta.md section 1 (premise), section 3.5 (consumers), section 3.6 (Shape B: ordinal not on the wire)
- Anchor: docs/product/architecture/adr-0411-an-allocation-id-is-an-opaque-random-value-and-is-never-reused.md
- Anchor: docs/product/architecture/adr-0413-an-allocation-row-carries-its-ordinal-and-the-current-allocation-is-the-highest-ordinal.md

## Expectation

An operator who deploys a workload and then restarts it sees, on `overdrive alloc status`, allocation ids that carry no meaning: each is `alloc-` followed by 32 lowercase hexadecimal characters, the same length for every workload, and none contains the workload's name or an attempt number. Across repeated restarts the rows are listed oldest first, the Attempt column counts up by one per row, and the allocation presented as current (the one the status headline and `workload describe` speak about) is the newest, including after the tenth restart, where a text ordering of `...-10` and `...-9` would have chosen the wrong one.

Contrasting cases, each differing by one input:

| Case | Input | Expected |
|---|---|---|
| short name | workload `a` deployed, restarted twice | three rows, ids all 38 bytes, newest is current |
| long name | workload with a name of about 120 characters deployed, restarted once | deploys and runs; ids still 38 bytes; no id contains the name |
| past ten restarts | workload restarted eleven times | twelve rows in creation order; the twelfth is current |
| delete and redeploy | the short-name workload deleted then deployed again | the new allocation's id is new, it is current, and it is listed after the rows of the earlier incarnation only if those rows are listed at all; no earlier id reappears |

What would refute it: an id containing the workload name or a trailing number, an id shorter or longer than 38 bytes, two allocations (ever, across the run) sharing an id, a current allocation that is not the newest, an Attempt column that skips or repeats, or a long-named workload whose deploy fails on an operating-system name limit that the opaque id removes.

Not claimed: the ordinal is not shown anywhere (feature-delta 3.6); removal of terminal rows belongs to the sibling feature `terminal-alloc-retirement`.

## Capture plan

One point-in-time capture on native metal, `cargo xtask metal run --exclusive -- env KEY=VALUE ... verification/harness/run-expectation.sh O09`: one `overdrive serve`, then `overdrive deploy`, `overdrive workload restart`, `overdrive alloc status`, `overdrive workload describe` and `overdrive workload delete` for the four cases above, recording verbatim stdout, stderr and exit codes. Evidence is captured during DELIVER or DEVOPS by someone other than the implementation author and judged by a different reviewer (`.claude/rules/verification.md`); this record states the claim only.
