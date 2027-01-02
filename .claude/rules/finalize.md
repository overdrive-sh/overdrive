# Document features before finalization

After a feature's implementation and review are approved, update the website
documentation and, when the feature warrants one, write a blog post before
finalizing the feature. The docs update is a required completion gate, not a
follow-up task, whenever the feature changes behaviour the docs describe.

**Not every feature gets a blog post. It depends on the feature.** Write one
when the feature gives a reader something to learn: a new capability, a change
an operator sees, or a design decision with serious alternatives worth
explaining. A small bugfix, an internal correction, or a refactor gets no post.
Record the decision and its one-line reason in the finalization record.

- Capture and review the feature's EDD expectations (`verification/expectations/`,
  `.claude/rules/verification.md`) before writing any docs page or blog post that
  mentions verification. Writing comes after the evidence. A post must never
  report a feature's own expectation as pending or uncaptured: capture it first.
  If it truly cannot be captured, stop and ask the user. Do not publish around it.
- Update the affected pages under `website/content/docs/` to describe the
  implemented behavior, operator-facing usage, and current limitations. Docs
  pages carry no evidence narration: a how-to, concept or reference page states
  the behaviour and the steps, never what we ran, checked or measured, how many
  runs, which run an output came from, map dumps or timings. Verification
  evidence lives in the EDD record and the blog post
  (`technical-writer` principles 10 and 12).
- When the feature warrants a post, write it under `website/content/blog/`
  explaining the feature, its rationale, and the engineering journey. Product documentation describes the
  current system; the blog may discuss the decisions and discoveries that led
  to it.
- Follow `website/CLAUDE.md` and use the repository's `technical-writer` skill
  for all website prose. Ground claims in the reviewed implementation and
  verified evidence. Distinguish measured results from goals and deferred work.
- Validate the content with the applicable existing website checks, including
  links, navigation, and blog discovery. Resolve failures caused by the change
  and record any pre-existing or environmental failures accurately.
- Dispatch an independent reviewer agent for the documentation and blog post
  the feature changed. If it changed neither, there is nothing to review.
  The reviewer checks factual accuracy against the implemented behavior and
  evidence, the decision story below, compliance with the technical-writer skill
  throughout the content, current limitations, links, and validation results. It
  also checks placement, not only accuracy: an accurate evidence passage in a
  docs page is a blocking finding, to be moved to the blog post or removed.
  Resolve blocking findings and obtain reviewer approval before finalization.
- Check in the documentation and post, and include their paths and validation
  results, reviewer verdict, and review artifact path in the finalization record.
- Close the GitHub issues the feature resolves. For each, verify with
  `gh issue view <N> --comments` that the delivered feature covers its scope,
  then close it with a comment that links the evolution record. Do not close an
  issue the feature only partly resolves: comment on what was delivered and what
  remains, and leave it open. Record the closed issues in the finalization record.

- Clean up the feature's working directory on the Metal box: the remote
  checkout and the build and scratch output its runs left there. The box's disk
  is shared by every workspace, and a finalized feature's leftovers fill it
  until other runs fail on `No space left on device`. Do this only after any
  evidence the finalization record needs has been pulled back
  (`cargo xtask metal pull`), and record the cleanup in the finalization record.

Do not mark the feature finalized while a required deliverable is missing or its
required validation or reviewer approval remains unresolved. Deployment and
publication are separate from this gate; completing the content does not
authorize publishing the site.

## The feature post tells its decision story

Before writing the blog post, read the feature documents, accepted ADRs, spike
findings and verification evidence. The post is an engineering blog post as the
`technical-writer` skill defines it (principle 12): the motivating problem, the
serious alternatives and why each lost, why the chosen approach fits and what it
costs, and what the delivered work proves and leaves unmeasured. Its voice and
vocabulary follow the same skill: "we" for the team's decisions, no agentless
passive for choices, and none of the workflow's people, roles, phase names, IDs
or process labels in reader-facing prose.
