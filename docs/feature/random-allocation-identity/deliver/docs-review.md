# Documentation review — random-allocation-identity

Reviewed: website/content/blog/allocation-ids-that-carry-no-meaning.mdx; website/content/docs/reference/cli.mdx; website/content/docs/how-to/delete-a-workload.mdx; website/content/docs/how-to/tunnel-into-a-vm-service.mdx.
Reviewer: independent documentation reviewer (nw-documentarist-reviewer), two rounds, 2026-12-31.

Round 1 — CHANGES_REQUESTED. Blocking: the post listed three model corrections instead of four and omitted the workload-deletion alignment; the Job restart result was not explained as by design (ADR-0335, #301). Non-blocking: unexplained bridge figures, forward promises, private terms ("capture", "goldens", "hazard variants"), process narration, an inaccurate "starts with one attempt" in delete-a-workload, an absolute "never reuses" in cli.mdx. Placement: docs pages clean.
Round 2 — B1 and B2 closed and all non-blocking items closed; three residual wording defects (a semicolon, the Attempt column described as universal rather than Job-only, the tunnel described as reading the ordinal instead of using it as a tie-break) plus an optional "bridge" wording; all four fixed by the orchestrator exactly as the reviewer worded them.
Final: approved after the round-2 fixes.

Validation (website/): bun run typecheck, bun run lint, bun run build, bun run assert:one-index, bun run test:blog — all pass.
