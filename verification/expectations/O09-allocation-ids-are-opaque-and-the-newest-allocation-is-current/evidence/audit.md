# O09 independent audit

Recorded verbatim from the independent reviewer's report (a different agent from the author and from the capturer), received 2026-12-31. The author did not edit the verdict or the per-claim results. Corrections the author made in response are listed in the README section "Correction after capture (2026-12-31)".

**Verdict: partially satisfied.** With points 1-5 of the correction request applied (wording only: nonexistent `alloc status` verb, Service-kind Attempt column, Service-kind headline, Job checks driving the exit status), every remaining claim is supported by the captured evidence. The unevidenced sub-claims are defects in the expectation's wording, which names surface the product does not have, not product defects.

## Per-sub-claim results

| Sub-claim | Result | Basis |
|---|---|---|
| ids are `alloc-` + 32 hex, 38 bytes, in every case | SUPPORTED | checks.tsv rows 5, 22, 42, 13 |
| same length across workloads | SUPPORTED | |
| no id contains the workload name or an attempt number | SUPPORTED for case L; vacuous for one-character names | the format check rules out trailing numbers |
| rows listed oldest first | SUPPORTED | checks.tsv rows 8, 25, 45; `Since` counters rise in `T-11-describe.out` |
| Attempt column counts up by one per row | NOT EVIDENCED | no such column for Services |
| allocation presented as current is the newest | SUPPORTED by proxy | exactly one Running row, the last; no headline exists |
| newest is current after the tenth restart | SUPPORTED | `T-trail.tsv`, `T-11-describe.out` |
| no id shared across the run | SUPPORTED within what describe shows | |

## Cases

| Case | Result |
|---|---|
| A (short name, restarted twice) | SUPPORTED |
| L (long name, restarted once) | SUPPORTED |
| T (past ten restarts) | SUPPORTED |
| D (delete and redeploy) | SUPPORTED |

## Job case (outside the four cases)

Product behaviour per ADR-0335 / #301, not an O09 defect. Product observation: the `Failed (backoff exhausted)` verdict on an operator-stopped Job reads misleadingly.

## Pinning

SHA `0e1911aa...`; source tree clean apart from `.serena/project.yml` and this directory; native substrate (`systemd-detect-virt` = none, `7.0.0-48-generic`); binary sha256 `d6c9d861...` built in-run; capture tooling is bash only, no `overdrive-*` crate.
