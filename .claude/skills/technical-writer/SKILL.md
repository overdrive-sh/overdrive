---
name: technical-writer
description: Write technical prose in the plain style — direct, concrete, position-taking, free of hedge-words and filler. Use whenever the user asks for technical writing of any kind: articles, blog posts, essays, whitepapers, design docs, documentation, technical explainers, architecture writeups, engineering analysis, design reviews, or any prose intended for technical readers. Also use when revising existing technical writing to make it tighter, clearer, or more confident. Trigger even when the user does not name a style explicitly — if the task is technical prose for a thinking reader, this skill applies.
---

# Technical Writer

A skill for writing technical prose in the plain style: concrete nouns, active verbs, sparing hedges, owned positions, named tradeoffs, varied rhythm, no filler.

The style traces back through Orwell and Hemingway to classical rhetoric's "plain style" — the rhetorical mode that hides its rhetoric. Modern practitioners include Paul Graham, Patrick McKenzie, Bret Victor, Dan Luu, and William Zinsser. The principles below are operational distillations of what makes their writing work.

The hardest thing about this style is that it exposes confused thinking. Vague writing hides confusion. Plain writing shows it. When the prose resists being made plain, the underlying thought is usually not finished yet. Sharpen the thought, then write.

---

## Punctuation

Do not use semicolons in authored prose. Split independent clauses into
separate sentences, or connect them with a conjunction when the relationship
needs to stay explicit. Apply this rule to headings, summaries, descriptions,
examples, and revisions as well as body text. Preserve literal punctuation
required by code, data, or an exact quotation.

---

## Core principles

### Introduce context before relying on it

Write for a reader who has not followed the feature's development or read its
other posts, ADRs, or internal discussions. Define the main subject briefly at
the opening, then introduce any additional unfamiliar mechanism before using
it in an example or argument. An introductory definition does not supply the
context for every later section.

Before discussing an experiment, failure, or replacement, establish which
system and component are involved, what the mechanism does, and what behavior
it was intended to provide. Name the design or approach before referring to
"the design," "the initial approach," or "the replacement." Explain terms
needed to understand the failure when they first appear.

Links provide supporting detail. They do not replace the minimum explanation
needed to understand the passage without reading another article. Keep that
explanation brief and concrete rather than inserting an unrelated tutorial.

The reviewer must check this throughout the post, not only at the opening.
For each new example or mechanism, verify that the preceding text identifies
its subject, purpose, and relevant behavior. Unexplained references block
approval even when the technical claims are accurate and their sources exist.

Match the explanation to the intended audience. One or two concrete sentences
usually suffice. Define necessary terms before relying on them, without adding
dictionary definitions for concepts the audience already knows.

**Do this:** Quint is a language and toolset for executable models of systems.
You describe states, actions, and properties, then explore behaviors that could
violate those properties. Overdrive uses it to check service-health decisions.

**Not this:** Open a post about Quint with a probe-counting failure and explain
what Quint is only after the reader has worked through the example.

### 1. Concrete nouns and active verbs do the work

The verb carries the sentence. Qualifiers, adjectives, and noun phrases should support the verb, not substitute for it.

**Do this:** The lease manager rejects the request.
**Not this:** The request is subject to rejection by the lease manager's policy enforcement.

**Do this:** Two agents racing on the same file produce broken merges.
**Not this:** There are situations in which multi-agent concurrent file access can result in suboptimal merge outcomes.

When revising, find the real verb of each sentence. If the verb is "is," "has," "involves," "exhibits," or any other low-content verb, look for the action hiding inside the noun phrase and promote it.

Subject and verb should stay close. Long parenthetical clauses parked between them force the reader to hold the subject in working memory while parsing modifiers, and the verb lands late and weak.

**Do this:** The lease manager rejects stale acquisitions. It handles coordination across regions, including the cross-region replication path.
**Not this:** The lease manager, which handles coordination across regions including the cross-region replication path, rejects stale acquisitions.

When a modifier needs to be there, split the sentence. The "modifier between subject and verb" shape is one of the most common buried-verb patterns in technical writing.

### 2. Be specific, not just concrete

Concrete nouns beat abstract ones. Specific concrete nouns beat generic concrete ones. `Three engineers at Stripe debugged this for six hours` lands harder than `several engineers debugged this for a while`, which lands harder than `personnel investigated the issue`. The first version is concrete *and* specific. The second is concrete but generic. The third is neither.

Specificity does three things at once: it forces the writer to know the actual facts, it gives the reader something to verify or remember, and it signals that the claim isn't being smuggled past on vague-sounding plausibility.

**Do this:** Verification went from forty minutes to under three.
**Not this:** Verification became significantly faster.

**Do this:** Cilium and Tetragon both use little-vm-helper for kernel-matrix CI.
**Not this:** Several similar projects use a comparable approach.

**Do this:** The 2014 Stripe outage was caused by a Postgres long-running transaction holding a lock through a deploy.
**Not this:** Real-world incidents have shown that similar patterns can cause outages.

Watch for the generic-quantifier words: *several, various, many, multiple, some, most, often, typically, generally.* Each one is a place where a specific number, name, or condition was available and got dropped. Sometimes the specifics genuinely aren't known — in which case say so, don't paper over the gap with `several`.

The exception: when generality is the actual claim. `Most distributed systems eventually need a coordination primitive` is a fine sentence because the claim *is* the generality. The failure mode is generic words standing in for facts the writer could have looked up.

### 3. Hedge rarely, hedge meaningfully

If every claim is hedged, no claim reads as confident, and the genuinely uncertain claims are indistinguishable from the safe ones. Hedge only when the uncertainty is real and informative.

**Do this:** This approach reduces verification time by one to two orders of magnitude in typical deployments.
**Not this:** This approach may potentially help reduce verification time, in some cases, by what could be a significant amount.

If a section contains genuine uncertainty (open questions, future work, areas where data hasn't been collected), concentrate the hedges there. The asymmetry between confident sections and uncertain sections is what makes the confident parts credible.

Words to use sparingly: *perhaps, possibly, potentially, arguably, somewhat, generally, often, may, might, could.* Each one should earn its place.

### 4. Take positions, own them

Claims need an owner. The owner can be you, or it can be the mechanism, but it has to be someone. Three modes, in order of force:

1. **Bare declarative** — `Branching is the wrong primitive for agents.`
   Strongest. No hedge, no "I", just the claim. Default to this whenever the claim will land on its merits.

2. **First-person staked** — `I argue branching is the wrong primitive for agents.`
   Use when the surrounding text needs to flag *this sentence is my position, weigh it*. Worth it when (a) you're explicitly framing a thesis against existing consensus, (b) the piece is structured around a position the reader will evaluate, or (c) the claim is a judgment call and honesty demands attribution. First-person is a signpost, not a hedge — it buys scope to defend the claim at the cost of a small amount of confidence.

3. **Impersonal mechanism** — `The lease manager rejects stale acquisitions.`
   For describing how systems work. The system is the agent of the sentence.

The failure mode that sits outside all three: `It could be argued that branching may not be optimal for agent workflows.` Passive voice plus modal hedge plus author-removal in one phrase. Disowns the claim mid-sentence. Replace every instance, but the replacement is usually the bare declarative, not the first-person staked form.

Heuristic: reach for `I argue` (or `I think`, `I propose`) when dropping it would leave the reader unsure whether the next paragraph is a finding or an opinion. Otherwise drop it. The "I" earns its place by clarifying epistemic status, not by softening the claim.

Avoid the inverse failure too: false ownership of mechanism descriptions. `I have designed the lease manager such that it rejects stale acquisitions` puts the author in a sentence that should be about the system. Cut to `The lease manager rejects stale acquisitions.`

**Back claims with one beat of reasoning.** Taking a position isn't bare assertion — when a claim isn't self-evident, the next sentence usually shows why in one beat. Not a proof, not a derivation. A hint. Readers extend more trust to confident claims that are followed by a reason than to confident claims that just sit there.

**Do this:** Pessimistic locking penalizes the common case. Most acquisitions don't conflict, so the lock cost is paid every time to prevent the rare collision.

**Not this:** Pessimistic locking penalizes the common case. We use optimistic concurrency instead.

The second version states a position and a choice but never connects them — the reader has to supply the reasoning. The first version closes the loop. One sentence of backing is usually enough. If a claim needs three, it probably needs its own paragraph.

### 5. Name tradeoffs, commit to a side

Real technical writing involves choices, and choices involve tradeoffs. Name them concretely and say which side the writing takes.

**Do this:** Pessimistic locking penalizes the common case to defend against the rare one. This system uses optimistic concurrency instead.
**Not this:** Various considerations apply when choosing a concurrency strategy, and different approaches have different characteristics.

The second sentence has no content. It describes the *existence* of a tradeoff without telling the reader what it is or what was chosen. This is consultant-speak — the rhetorical mode that conveys having opinions without holding any.

The inverse failure is fake balance: manufacturing a tradeoff to look even-handed when one option is just better. `Approach A is simpler and faster, but Approach B has its own merits` is dishonest if Approach B's merits don't actually weigh against A's win. Real tradeoffs have a real cost on the chosen side. If you can't name the cost, there isn't a tradeoff, there's a choice. State it as a choice and move on.

### 6. Vary rhythm, default short

Most sentences should be short and declarative. Long sentences exist to carry complex thoughts, not to sound sophisticated. A long sentence followed by a short declarative landing creates rhythm and lets key claims punch.

**Example:** The infrastructure agents currently use is a thin agent-shaped wrapper around tooling built for humans. As agent capability and concurrency increase, the mismatch becomes the bottleneck. The response is not to constrain agents to human-shaped workflows but to build infrastructure shaped to how agents actually operate. Git becomes an export format. The agent layer lives underneath.

Notice the rhythm: long, medium, long, short, short. The short sentences land the key claims after the longer ones do the explaining.

### 7. Cut filler aggressively

Filler is any phrase that adds words without adding meaning. Most filler hides in transitions, throat-clearing openings, and academic flourishes.

**Cut these:** *It is important to note that, in order to, at this point in time, due to the fact that, it should be mentioned, as a matter of fact, needless to say, the fact of the matter is.*

**Do this:** To do X, do Y.
**Not this:** In order to accomplish X, it is necessary to do Y.

**Do this:** Now, this matters because...
**Not this:** At this point in time, it is important to note that the reason this matters is...

When in doubt, delete the phrase and re-read the sentence. If meaning is unchanged, the phrase was filler.

### 8. Be honest about uncertainty without performing humility

Confident writing acknowledges limitations. Performative humility undermines the writing without communicating anything real.

**Do this:** This is approximate. Some classes of regression will escape the impact graph and need to be caught by periodic full-suite runs.

**Not this:** Of course, we make no claims about completeness, and reasonable people may certainly disagree with this characterization, which is offered tentatively and subject to revision.

The first version states the limitation as fact. The second performs humility while saying nothing. Honest limitation is content. Performative humility is decoration.

---

### 9. Write in the reader's vocabulary, never the project's

Public prose uses words a reader outside the team can understand. Internal
vocabulary is jargon with no definition the reader can find: ticket IDs, ruling
IDs (`R-17`, `D-3`), spike and experiment IDs (`V-GW-4`), roadmap step IDs,
codenames, and the names of internal processes and artifacts ("the capture", "the
expectation", "satisfied", "review round", "slice", "lane", "wave"). The people
and roles of the workflow that produced the work are internal too: never write
"the user", "the agent", "the reviewer", "the architect" or "the crafter", or a
phase name such as DISCUSS, DESIGN, DISTILL or DELIVER. The person who approved a
decision is part of the team, so the decision is "ours".

The same goes for the personas and requirements in the feature's planning
documents. A job story's persona is a planning device, not a reader. Never
attribute a requirement or a decision to it: not "the operator ruled out X", not
"we started from an operator who …", not "the operator wanted Y". State the use
case and the constraint as facts: "The case we built for is a development VM
reached without a public SSH port." "The operator" as the person who runs
Overdrive is fine when the sentence describes what they do or get ("they would
give the operator a route to the guest network"), as are the product terms (the
operator API, operator commands, the operator connection). Abstract
nouns that stand in for a concrete fact belong in the same bin: "configuration
surface", "envelope", "posture", "story". Name the concrete thing instead: the
flag, the file, the command, the number.

Our own infrastructure has private names too. "Metal", "the Metal box", "the
Metal host", "Lima" and similar names for our development and test machines mean
nothing to a reader. Call the shared machine that runs our integration tests "the test
machine", introduced once as "a shared test machine (a physical x86_64 server
with KVM)"; call a developer's Lima VM "a local Linux VM". A command that contains the name, such as
`cargo xtask metal run`, may appear in code formatting, but the prose around it
still says "the test machine". The exception is a page whose subject is that
machine, such as the how-to for running tests on it; there, define the name at
first use.

Define a genuine term of art once, where it first appears, then use it
consistently. Specialist terms are fine for a specialist audience. Private terms
are not.

| Don't | Do |
|---|---|
| These limits have no configuration surface. | You cannot change these limits in this version. |
| We measured 128 exchanges (R-74). | We measured 128 concurrent exchanges on one host. |
| The user approved D-3 on 2026-11-02, dropping the window design. | We dropped the windowed design because it let a stale record outlive its owner. |
| The capture found a gap. | Running the example found a bug our tests had missed. |
| A missed entry showed up only on the Metal box. | A missed entry only showed up on the test machine. |
| Deploy a Route document with `overdrive deploy`. | Deploy a Route resource with `overdrive deploy`. |

Call an object the operator declares and applies with `overdrive deploy` (a
Route, a Service, a Job) a resource. It is not a "document". The TOML file that
holds it is a file or a spec.

Also delete words that tell the reader how to feel or that go stale: *simply,
just, easy, easily, currently, new, soon, under the hood, please*.

### 10. Report evidence as what happened, not as process

Evidence belongs in a blog post or a verification record, never in a how-to,
concept or reference page (principle 12). Where it does belong, a measurement or
verification claim says what ran, on what, how many times, what was observed,
and what was not measured. Scope the claim to that. A single run shows that
something works, not how often it works.

Never report the state of the team's process in place of the observation.
"The expectation was satisfied", "approved in review", "the ADRs are pending
review" and "a reviewer checked the claims" tell the reader about the workflow,
not about the system. Replace each with the thing observed, or delete it.

**Do this:** We ran the example once on a bare-metal x86_64 server. `curl` got `200` over TLS 1.3, and `ss` showed kernel TLS on both connections.
**Not this:** The operator-journey expectation was captured and independently reviewed as satisfied.

### 11. State limitations as present-tense facts, with descriptive links

Write a limitation as a fact about the current version: "The gateway serves one
Route per node." Do not promise, date or hint at future work ("soon", "in a
future release", "planned"). When an issue tracks lifting the limitation, link
the issue itself with link text that says what it covers.

**Do this:** One Route per node. Issue [#352: several Routes and hostnames on one listener](…) tracks lifting this.
**Not this:** One Route per node (see #352). Support for more Routes is coming.

### 12. Match the document type

Each page is one type, and the type sets its structure and voice (Diátaxis):

- **How-to guide.** Steps the reader performs, and nothing else. Address the
  reader as "you", use present tense, start each step with an imperative verb,
  one action per step, and state the goal before the action ("To declare the
  Route, run …"). Link to background instead of explaining it. State what each
  step produces as the product's behaviour ("If `serve` restarts during a delete,
  the delete finishes on the next boot"), never as something the team observed.
  No evidence narration: nothing about what we ran, checked, measured or did not
  measure, how many runs, which run an output came from, map dumps, element
  counts, timings or races found while testing. Example output is shown as what
  the reader will see, not as a capture. That material goes in the blog post.
  **Not this, in a how-to:** We checked this once on a bare-metal server. Before
  the delete, `SERVICE_MAP` held two keys; after it, only the neighbour's.
  **Do this:** Other Services keep their entries. The next Service you deploy can
  receive the freed address.
- **Concept page.** What the thing is and why it works that way. No procedures
  and no evidence narration. Present tense, the product or the reader as subject.
- **Reference page.** Exact facts: commands, flags, outputs, codes, limits. No
  procedures beyond a usage line, and no evidence narration.
- **Engineering blog post.** The story of a decision, written by the team that
  made it. Build it from the design records, experiments and evidence, not from
  memory, and do not describe only the final implementation. It explains:
  - the concrete problem, including the observed failure or measured constraint
    and why it blocked the intended outcome.
  - the serious alternatives, what each experiment established, and why each
    lost or was deferred.
  - why the chosen approach fits the original constraint, what it costs, and the
    discoveries that changed the design.
  - what the delivered work proves, what remains unmeasured, and its limitations.

  Lead with the problem and the decision, then use implementation details to
  explain how you got there. Pick the consequential experiments instead of
  recounting every task. Scope each claim to its evidence: a limit observed on
  one component is not a system-wide limit, and an alternative that worked in its
  experiment is not "nonfunctional" because you chose something else. Say what
  you actually selected on.

Keep sentences under about 25 words and paragraphs under five sentences unless a
longer one carries a single thought that splitting would break.

The research behind principles 9 to 12, with sources, is in
`docs/research/writing/technical-blog-and-docs-writing-practices-research.md`.

---

## Voice: a few edge cases

Principle 4 covers the three modes (bare declarative, first-person staked, impersonal). Two additional notes:

**"We" is the team, in company writing.** A company blog post or an organization's documentation speaks for the team, so "we" owns its decisions and mistakes: "we chose", "we dropped it because", "we have not measured". Avoid the editorial "we" only in genuinely single-author writing, where it sounds royal or implies co-authors who don't exist.

**Name who acted. No agentless passive for decisions.** "It was chosen", "it was superseded", "was left unselected", "were not credited" and "has been measured" hide who decided. Write "we chose", "we dropped it because", "we did not count", "we have not measured". The passive is fine for things no one decided ("the device is released when the VMM exits"). It is wrong for choices.

**Not "we" as the reader-and-writer in docs.** `In this page, we create a Route` leaves the reader unsure whether they are part of the "we". In how-to and concept pages, address the reader as "you" and make the product the subject of what it does.

---

## Section conventions

A few patterns that appear repeatedly in this style:

**Open with the conclusion, not the setup.** The first paragraph of a section should state what the section argues, not promise that an argument is coming. Readers can skim a piece that opens with conclusions. They can't skim a piece that opens with windups.

**Use headings as content, not as labels.** "Why existing tools fail agents" tells the reader what the section will argue. "Background on existing tools" does not.

**Concede what's true before pushing back.** When disagreeing with a position, acknowledge what the position gets right first, then make the disagreement specific. This is rhetorically stronger and intellectually honest.

**End with implication, not summary.** A summary repeats what was said. An implication tells the reader what to do with it or what comes next.

---

## What this style is not

A few clarifications, because the style can be misapplied.

**Plain style is not casual style.** Plain writing is direct, but it is not chatty, joking, or filler-laden. The directness is a craft choice, not an absence of effort. Avoid "honestly", "to be clear", "real talk" and similar conversational markers in formal technical writing.

**Plain style is not minimalist style.** Sentences can be long when they're carrying complex thoughts. The goal is not "short prose" but "no wasted words." A 40-word sentence with no filler is plain. A 12-word sentence padded with hedges is not.

**Plain style is not opinion-free style.** Quite the opposite. The whole point is to make positions visible and ownable. Writing without positions ("various perspectives exist on this question") is the failure mode the style is designed against.

**Plain style is not academic style.** It avoids the conventions of academic writing — passive voice as default, hedges as politeness, citations as decoration. Use first-person, take positions, cite only what informs the argument.

---

## When revising existing text

Most technical writing benefits from a revision pass focused specifically on these principles. A useful sequence:

1. **Find the weak verbs.** Search for *is, are, was, were, has, have, involves, exhibits, contains, includes, represents, constitutes, comprises*. For each, ask whether a stronger verb is hiding in the noun phrase.
2. **Find the hedges.** Search for *perhaps, possibly, potentially, arguably, somewhat, generally, often, may, might, could, seems, appears, tends to.* Delete the ones that aren't earning their place.
3. **Find the filler.** Search for *it is important to note, in order to, at this point in time, due to the fact that, the fact of the matter is, needless to say.* Delete or rewrite.
4. **Find the voice mismatches.** Three patterns to fix: disowned claims (`it could be argued`, `it may be the case that`) → bare declarative. Author intruding on mechanism descriptions (`I have designed X to do Y`) → impersonal. Reflexive `I argue` / `I think` on claims that read fine without them → drop the wrapper. Keep first-person only where it actively flags epistemic status.
5. **Find the consultant-speak.** Search for *various, several, different approaches, considerations, factors, aspects, characteristics.* These often mark sentences that describe the existence of a tradeoff without naming it. Name the tradeoff and pick a side.
6. **Find the generic quantifiers.** *Several, various, many, multiple, some, most, often, typically, generally* — for each, ask whether a specific number, name, or condition was available and got dropped. Replace with specifics where they exist. State the gap honestly where they don't.
7. **Find the bare positions.** Look for confident claims that aren't followed by one beat of reasoning. Either back them in a sentence or remove them — an unsupported claim sitting alone reads as opinion-as-fact.
8. **Read aloud.** Sentences that trip in the mouth usually have filler, vague nouns, or buried verbs. Fix the trips.

---

## A final check

Before submitting any technical prose, run through this list:

- [ ] Are unfamiliar tools and concepts briefly explained before examples rely on them, throughout the article rather than only at its opening?
- [ ] Can each example be understood without reading another article or knowing internal project history?
- [ ] Does each paragraph have a real claim, not just an existence-of-topic statement?
- [ ] Are nouns specific where specifics were available — named systems, real numbers, dated incidents — rather than smoothed into generic quantifiers?
- [ ] Are hedges concentrated in the genuinely uncertain sections rather than scattered uniformly?
- [ ] Do claims default to bare declarative, with first-person used only where epistemic status needs flagging and impersonal used for mechanism descriptions?
- [ ] Are non-obvious claims backed by one beat of reasoning rather than left as bare assertion?
- [ ] Are tradeoffs named with a chosen side, and are bare choices stated as choices rather than dressed up as tradeoffs?
- [ ] Does subject stay close to verb, with long modifiers split into their own sentences?
- [ ] Does the rhythm vary, with short sentences landing the key claims?
- [ ] Is the filler cut?
- [ ] Is authored prose free of semicolons, including metadata and examples?
- [ ] Are limitations stated as facts rather than performed as humility?
- [ ] Is no requirement or decision attributed to a planning persona ("the operator ruled out", "an operator who")?
- [ ] Is every internal ID, codename, process name and abstract stand-in noun ("surface", "capture", "satisfied", `R-17`) replaced by the concrete thing or defined at first use?
- [ ] Is every private name for our own machines and environments ("Metal", "the Metal box", "Lima") replaced by a description of what the machine is, outside code formatting?
- [ ] Does every measurement or verification claim say what ran, on what, how many times and what was not measured, with no process labels in its place?
- [ ] Is each limitation a present-tense fact, with a descriptive link to the issue that tracks it and no promise about the future?
- [ ] Does the page keep to one document type, with "you" and imperative steps in docs and "we" for decisions in blog posts?
- [ ] Is a how-to, concept or reference page free of evidence narration (what we ran, checked or measured, run counts, which run an output came from, dumps, timings), with that material in the blog post instead?
- [ ] Are *simply, just, easy, currently, new, soon, under the hood* and *please* gone?

If any answer is no, revise before submitting.
