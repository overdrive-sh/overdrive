// Hazard variants of the workflow terminal protocol. Each removes one decision's rule; each expects a counterexample.
// One hazard per decision: D-WT (ADR-0403), D-WS (ADR-0404), D-B1 (ADR-0405), D-WR (ADR-0407).

// D-WT (ADR-0403): the row is published only from a Terminal already durable in the journal.
// Hazard (today's ordering): the row is published from the decided status before the append. Shortest counterexample: Start, the
// body decides Completed, PublishEarly (observers saw Completed), the disk fails, the append fails and the task ends (claim
// released), the external steps now behave differently (ExtSet Failed), Start re-drives, the body decides Failed, PublishEarly:
// two outcomes were published.
module wt_bugPublishBeforeAppend {
  import workflow_terminal(EARLY = true, INFRA = false, STALE = false, NODEDUP = false, REC = false, COARSE = false, FB = 2, EB = 2).* from "../workflow_terminal"
}

// D-WS (ADR-0404): an infrastructure fault never becomes a terminal status.
// Hazard (today's behaviour): a failed step-result append ends the drive and the body decides FailedInfra, which flows the normal
// terminal path. Shortest counterexample: the disk fails, Start, the step append fails and the task decides FailedInfra (StepFailInfra), the disk
// heals, the Terminal append succeeds: FailedInfra is durable and is published. No early publish is needed.
module wt_bugInfraTerminal {
  import workflow_terminal(EARLY = false, INFRA = true, STALE = false, NODEDUP = false, REC = false, COARSE = false, FB = 2, EB = 2).* from "../workflow_terminal"
}

// D-B1 (ADR-0405): `start` takes the claim first and loads the journal under it.
// Hazard (load before claim, trusting the snapshot): a start loads the journal (no Terminal), another start drives the instance to
// a Terminal and finishes (claim released), the stale start takes the claim, trusts its snapshot and re-drives: a second Terminal
// entry is appended (the store has no dedup) and the task's decided status is published.
module wt_bugStaleLoadBeforeClaim {
  import workflow_terminal(EARLY = false, INFRA = false, STALE = true, NODEDUP = false, REC = false, COARSE = false, FB = 2, EB = 2).* from "../workflow_terminal"
}

// D-WR (ADR-0407, idempotent retry): a failed Terminal append may have committed; the retry reconciles first and treats the identical
// entry already journaled as success.
// Hazard (the retry appends blindly): Start, the body decides, the disk fails, the append fails AFTER committing (the Terminal is
// durable), the disk heals, the retry appends again: a second Terminal entry (tcount 2).
module wt_bugRetryNotIdempotent {
  import workflow_terminal(EARLY = false, INFRA = false, NODEDUP = true, STALE = false, REC = false, COARSE = false, FB = 2, EB = 2).* from "../workflow_terminal"
}
