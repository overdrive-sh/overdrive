# O10 — Superseded allocations are retired, and deleting a workload leaves no allocation rows

Status: `pending` — authored at DISTILL, before any evidence exists; no capture, no audit
Surface: O — operator CLI output (`overdrive deploy`, `workload restart`, `workload describe`, `workload delete`, `alloc` listing)
Execution substrate: `native-metal`
Walking skeleton: no; bounded operator journey

## Expectation

An operator deploys a Service, restarts it several times, and reads the workload with
`workload describe`. The listing shows the allocation that runs now and at most one more; every
allocation that ended and was replaced is gone from the listing, and the Job-style Attempt column,
where it is shown, counts by the ordinal of each allocation it lists, not by the position of the
row. The restart budget no longer reports an exhausting claim that a replacement has since
cleared. If an allocation that was replaced had failed to obtain its workload identity, the
describe output says so in one line, `svid issuance failures of retired allocations: <N>`, and N
equals the failures the listing showed before the restarts, not fewer and not more. When the
operator then deletes the workload, the delete is reported complete only once no allocation of
it is listed; a leased or still-cleaning-up allocation delays completion instead of being
abandoned. Deploying the same id again starts at Attempt 1 with no old rows and no retired-failures
line.

A contrasting case runs beside it: a workload that was deployed once and never restarted shows
its single allocation unchanged after the loop has run for a long time (nothing is retired while
every row is needed).

## Anchors

- Anchor: boundary scenarios 1, 6, 9 and 12 in `docs/feature/terminal-alloc-retirement/feature-delta.md` section 5.
- Anchor: D9 (ordinal on the wire) and D12 (retired SVID failure total) in the same document, section 2.
- Anchor: `docs/feature/terminal-alloc-retirement/distill/test-scenarios.md`, scenarios TAR-01, TAR-08, TAR-09, TAR-28.

## Verification

One capture against the built default-feature `overdrive` binary on native metal, at the delivery
commit: the transcript of the deploy, the restarts, `workload describe` after each, `workload
delete` and the redeploy, with the allocation identifiers and ordinals listed at each step, and the
cleanup delta of the node. Passing requires: the listing bounded as above after the restarts; every
retired identifier absent from the listing; the retired-failures line present and equal to the
failures recorded only when identity issuance was made to fail for the replaced allocations, and
absent otherwise; the deleted workload listing no allocation at completion; the redeploy starting at
ordinal 1; the contrast workload unchanged. The expectation is a feature receipt, not a regression
test: the recurring contract is carried by the in-process tests of the feature, and a state that
could not be produced (for example no failing identity issuance on the host) is recorded as not
captured, never narrated.
