# Research: Dedicated code-review agents for Overdrive (adversarial, subtractive, bug hunter, security, performance)

**Date**: 2026-12-08 | **Researcher**: nw-researcher (Nova) | **Confidence**: Medium (see per-claim marks) | **Sources**: 38 fetched or searched, plus repo rules

Consumer: the author of the four project-local `.claude/agents/` definitions (subtractive, bug hunter, security, performance). The adversarial lens is the existing global agent `nw-software-crafter-reviewer`, dispatched with `model: sonnet`; it has no project-local definition (Section 4, Section 8.1). This document creates none of them.

Scope note: `.claude/rules/development.md` § "Every code review round runs five reviewers" names five lenses (adversarial, subtractive, bug hunter, security, performance). The user approved the performance lens on 2026-12-08; the evidence for it and its cost are in Sections 3.5 and 8.5.

Confidence marks used below: **[H]** two or more independent sources, or one primary source read in full. **[M]** one primary source read, or several secondary summaries. **[L]** abstract-only, search-snippet-only, or from memory. Anything from memory is also tagged **(memory)**.

---

## 1. Executive summary

1. **Each lens answers one question and may return nothing.** The strongest published design signal is narrowness: Anthropic's security-review prompt restricts what it files to issues newly introduced by the diff, excludes whole classes of finding, and sets a confidence floor. Anthropic's own Claude Code guidance warns that "a reviewer that's asked to find problems will always find *something*" and tells users to keep "skip style" in the prompt. [M-H]
   **Read broadly, file narrowly.** The same prompt (W1) opens with a repository-context research phase and traces data flow from inputs through untouched code to sensitive operations; its "newly added by this PR" limit governs what is filed, not what is read. Every lens therefore reads the callers of each changed function, the functions and traits it calls, the owners of the state it touches, and the pinned design, and files a finding outside the diff only when its trace starts from a changed line (the change newly makes it reachable or newly breaks it). A pre-existing defect the change does not reach is one line in `not_checked` (W1 "newly added"; `design.md` § "No unrequested scope"). [M]
2. **Every finding carries a checkable trace, and the trace is the false-positive control.** Evidence that LLMs misjudge correct code (arXiv 2508.12358, 2603.00539) and fail to reason correctly about vulnerabilities (arXiv 2312.12575) is consistent: unsupported verdicts are unreliable, and self-reflection without external evidence does not fix them (arXiv 2310.01798). The remedy that held up in the abstracts is checking a claim against external evidence (tests, the cited code), not asking the same model to reconsider. [M]
3. **Orchestrator-routing needs a fixed finding schema.** The routing in `.claude/rules/development.md` (production code → crafter, tests and conformance drivers → acceptance designer, contract gaps → architect) works only if each finding names its owner, a defect class from a closed list, a location, and a dedup key. Section 6 gives the field list. SARIF's result model (level, kind, baselineState, codeFlows, fingerprints) is a useful vocabulary, but Overdrive should use a smaller YAML shape, not SARIF itself. [M]
4. **The adversarial lens is `nw-software-crafter-reviewer`; the other four lenses do not copy its shape.** The adversarial lens's Overdrive-specific checks (design fidelity, vertical slices, `should_panic` scaffolds, the Quint conformance checklist, ground the premise) live in `CLAUDE.md` and `.claude/rules/*`, which reach every subagent, so a project-local adversarial definition would restate them. Two differences from the shared contract remain and both are handled at dispatch: the agent pins Haiku, which the orchestrator overrides with `model: sonnet`; and it returns a verdict YAML with `defects[]` (`severity`, `location`, `description`, `suggestion`) rather than the Section 6 finding list, which the orchestrator routes by owner under `development.md` § "Every code review round runs five reviewers" (production code → crafter, tests → acceptance designer, contract gap → architect). The four project-local lenses (subtractive, bug hunter, security, performance) keep their own shape: one question each, findings not verdicts, `fix_direction` not a written fix, no `Task`. [H, direct read]
5. **Model: `sonnet` for every lens (the adversarial lens by dispatch-time override, the four project-local lenses in their frontmatter).** This follows the repo directive. The fetched evidence does not show that a larger model improves review precision; it shows that spent tokens correlate with quality (Anthropic: token usage explained about 80% of performance variance on BrowseComp) and that multi-agent runs cost about 15x a chat. Haiku fits "simple jobs" per Anthropic's guidance; trace-requiring lenses are not simple. [M]
6. **Lens ownership is by remedy and by question, not by topic.** Section 7 gives an ownership table with a tiebreak per overlap. Two cross-lens rules matter most: unwired code is the adversarial lens's finding when the code is new and meant to be reached, and the subtractive lens's finding when it was reached and no longer is; and a subtractive removal proposal that touches validation, authorization, or cleanup needs the security or bug lens to confirm before the orchestrator acts.
7. **A separate verifier agent is a proposal, not part of this design.** `.claude/rules/design.md` § "No unrequested scope" forbids adding it unasked. Section 8 states the failure it would prevent, its cost, and the cheaper alternative (require traces the orchestrator can spot-check mechanically).
8. **A fifth lens, performance, is also a proposal, and the evidence for it is mixed.** What supports it: Overdrive's repo already carries a body of performance rules no current lens owns (pre-sizing, no blocking `std::fs` in `async fn`, zero steady-state disk reads, hot-path budgets in designs, BPF verifier budgets), and the repo's one documented large latency defect (#283, a 12 s stop) was found by native measurement, not review. What counts against it: no published study shows an LLM reviewer finds performance defects reliably (the closest benchmarks, SWE-Perf and SWE-fficiency, test optimising code and report agents far from expert level), and the repo forbids latency or percentile claims without a benchmark run under exclusive admission, so a reviewer without a profiler can only offer complexity arguments. The method, evidence rule and boundaries are in Sections 5.5, 6 and 7. The honest recommendation in Section 8.5 is to try the cheaper alternative first: fold a short "work on the hot path" checklist into the subtractive lens (redundant work is its remit) and the bug hunter (blocking, locks, unbounded growth on Overdrive's own path), and add the fifth agent only if two rounds show those lenses missing performance findings that a later measurement confirms. [M-L]

---

## 2. Method and sources

**Repo read**: `.claude/rules/development.md` (§ "Every code review round runs five reviewers", "Delegate code scrutiny to the review agent", "Ground the premise", "Production code is not shaped by simulation", "Deletion discipline"), `CLAUDE.md` (all sections named in the brief), `.claude/rules/design.md`, `rust.md`, `testing.md`, `reconcilers.md`, `workflows.md`, `spike.md`, `verification.md`, `debugging.md`, `domain-naming.md`, `.claude/agents/quint-modeler.md`, `~/.claude/agents/nw/nw-software-crafter-reviewer.md` (first 130 lines). The frontmatter of all 20 `nw-*-reviewer` agents was grepped (model, tools): every one is `haiku`; tools are `Read, Glob, Grep` or add `Task`. The other nw reviewers' bodies were not read.

**Web, fetched with content** (access date 2026-12-08):

| # | Source | Used for |
|---|---|---|
| W1 | github.com/anthropics/claude-code-security-review `claudecode/prompts.py` | Security prompt design |
| W2 | code.claude.com/docs/en/best-practices | Fresh-context reviewer, read-only tools, "skip style", cost |
| W3 | anthropic.com/engineering/multi-agent-research-system | Token cost, subagent task contracts, judge design |
| W4 | cursor.com/blog/bugbot-learning | Resolution-rate metric, learned rules |
| W5 | arXiv 2403.18624 (PrimeVul) | LLM vulnerability detection reliability |
| W6 | arXiv 2310.01798 (Huang et al.) | Self-correction without external feedback |
| W7 | arXiv 2405.13565 (AutoCommenter) | Industrial LLM review comments |
| W8 | arXiv 2312.12575 (SecLLMHolmes) | LLM security-reasoning reliability |
| W9 | arXiv 2603.11078 (CR-Bench) | Review-agent signal-to-noise |
| W10 | arXiv 2508.12358 | LLMs mislabel correct code as defective |
| W11 | arXiv 2603.00539 | Same; "Fix-guided Verification Filter" |
| W12 | docs.rs/tokio `select!` cancellation-safety section | Cancel safety |
| W13 | rustsec.org/categories | Advisory categories |
| W14 | Firecracker `docs/design.md` | Trust boundaries, jailer, seccomp |
| W15 | Cloud Hypervisor `SECURITY.md` | Vulnerability definition, AI reports |
| W16 | Cloud Hypervisor `docs/threat-model.md` | Untrusted entities, scope |
| W17 | Microsoft Learn STRIDE page | STRIDE definitions |
| W18 | OASIS SARIF 2.1.0 | Table of contents only (the fetch returned the first 100k characters, which stopped before the result-object section) |

**Added for the performance lens** (access date 2026-12-08). Repo read: `benchmarks/methodology.md` (first 80 lines), `benchmarks/catalogue.md`, the headings and result paragraph of `docs/analysis/root-cause-analysis-vm-lifecycle-latency-283.md`, the file list under `benchmarks/results/`, and `vendors/linux/include/linux/bpf.h` (one grep). Rule sections were read from the project context loaded for this task (`rust.md`, `design.md`, `testing.md`, `development.md`, `CLAUDE.md`). Not read: the bodies of `docs/research/dataplane/bpf-verifier-complexity-and-perf-optimization-research.md`, `docs/research/orchestration/vm-lifecycle-latency-283-comprehensive-research.md`, `docs/evolution/2026-09-12-vm-lifecycle-latency.md`, ADR-0300 to ADR-0305.

| # | Source | Used for |
|---|---|---|
| W19 | Rust Performance Book (N. Nethercote), "Profiling" and "Heap Allocations" chapters | Profile-to-find-hot-spots rule, profiler list, allocation guidance, DHAT |
| W20 | Brendan Gregg, "The USE Method" | Resource-based checklist, saturation, burst caveat |
| W21 | Alice Ryhl, "Async: What is blocking?" (ryhl.io) | 10 to 100 microseconds between `.await`, `spawn_blocking`, blocking consequences |
| W22 | Shypula et al., "Learning Performance-Improving Code Edits", arXiv:2302.07867 (abstract) | LLMs optimising code, evaluation on a simulator |
| W23 | docs.rs `redb::Durability` | Commit durability levels |
| W24 | Firecracker `SPECIFICATION.md` | Boot-time and memory-overhead targets and how they are measured |
| W25 | docs.rs `tokio::sync::mpsc` | Bounded vs unbounded channels, backpressure |
| W26 | docs.kernel.org `bpf/verifier` | Verifier state pruning |
| W27 | Overdrive `benchmarks/methodology.md` and `benchmarks/catalogue.md` | Benchmark protocol and the five families that exist |

**Search snippets only (performance lens)**: arXiv:2412.03578 (PerfCodeGen), arXiv:2507.12415 (SWE-Perf), arXiv:2511.06090 (SWE-fficiency), arXiv:2601.18844 (hybrid static analysis and LLM alarm triage), a dev.to blog benchmark of six models on 54 pull requests (anecdotal, not cited as evidence). Fetch results that gave nothing usable: Rust Performance Book "Introduction" (no measurement guidance on that page), kernel `bpf/verifier` page (no instruction-limit figure; the figure was taken from `vendors/linux` instead), Cilium "tuning" page (no benchmarking methodology on it), tokio mpsc page (nothing on memory exhaustion).

**Web, search snippets only (lower confidence)**: Cilium Ada Logics audit (CNCF blog and OSTIF via search), Kubernetes 2019 Trail of Bits audit (search results; the Kubernetes blog fetch returned only its introduction), ANSSI Rust guide (search results; the guide's language chapter returned 404), Anthropic `code-review` plugin (marketplace and deepwiki summaries; the command file returned 404), HalluJudge (arXiv 2601.19072, snippet).

**Fetch failures**: `claude-code/plugins/code-review/commands/code-review.md` (404, two URLs), Cloud Hypervisor `docs/security.md` (404), ANSSI `04_language.html` and `05_language.html` (404), Trail of Bits testing-handbook preview (404), clippy lint index (redirect, not followed; the repo's own rules already name the relevant lints), Cilium audit PDF (image-only text).

**Not searched**: Google/Meta/GitHub/CodeRabbit/Graphite internal engineering posts beyond Cursor and Anthropic; redb documentation; aya documentation; Rust unsafe-code-guidelines repository. See Knowledge gaps.

---

## 3. Per-reviewer findings

### 3.1 Adversarial (faithful to the pinned design, honestly tested)

**Method findings**

- **Spec-conformance review against the written contract, not against the code's own comments.** Anthropic's guidance for a spec-driven review is: "use a subagent to review the rate limiter diff against SPEC.md, check every requirement is implemented and the listed edge cases have tests, report gaps that affect correctness and skip style" (W2). The same page says a reviewer in a fresh subagent "isn't swayed by the reasoning that produced the code." [M: single vendor source, direct quote]
- **Over-flagging risk is real for spec checking.** LLMs "often misclassify correct code as non-compliant or defective" when checking code against natural-language requirements, and "prompts that ask for explanations and proposed corrections produce higher misjudgment rates" (W10, W11 abstracts). W11 proposes a "Fix-guided Verification Filter" that treats a proposed fix as counterfactual evidence and checks original and revised code against tests. [M: two independent abstracts agree; mechanism details not read]. Consequence for the adversarial agent: require it to quote the contract clause and the diverging code line side by side, and do not ask it to write fixes.
- **Repo-specific rejection list already exists.** `development.md` § "Every code review round runs five reviewers" lists the adversarial lens: "Invented API surface, contract drift, testing theater, vacuous passes, unwired code, scaffold leftovers." `CLAUDE.md` § "Implement to the design" says "A green suite over a divergent API is a rejection, not an approval." `testing.md` § "Quint conformance" gives a seven-item per-driver checklist and names the rejects (empty handlers, `_ => {}` arms, `Sim*` reads in `from_driver`, `#[cfg(any())]` without the `pending-owner-api` marker). `verification.md` § "The different fox audit" gives the stance for evidence review: "default to refuted if the capture is narrated rather than executed". [H: repo]
- **Mutation-style reasoning without a mutation tool.** Mutation testing is disabled in this repo (`CLAUDE.md` § "Mutation Testing Strategy"), so the adversarial agent cannot ask for a kill-rate gate. It can still reason: for each new assertion, name one edit to production code (flip a comparison, delete a match arm, return a default) and say whether any test in the diff would fail. A test where no plausible edit fails it is a vacuous pass. The standard definition of mutation analysis is textbook knowledge **(memory)** [L]; the repo's `testing.md` § "Mutation testing (cargo-mutants)" describes the same question ("do the tests actually assert on the thing that matters?") and is the in-repo citation. [M]
- **RED-scaffold honesty.** `testing.md` § "RED acceptance scaffolds and activation": a pending test must be `#[should_panic(expected = "<semantic RED>")]` with an `expected` that names the failing assertion, not a placeholder. A body that is only `panic!("Not yet implemented")` is not an authored acceptance test. [H: repo]
- **Test lanes the lens must check**: tests never spawn the `overdrive` binary; placement declaration present (`#[overdrive_test(...)]`); integration gating by `integration-tests`; no percentile or cohort assertions in a test lane (`testing.md` § "Classify external execution before writing it"). [H: repo]

**Rust/systems specifics**: none beyond the repo rules; this lens is about conformance, not defect classes.

### 3.2 Subtractive (simplifier)

**Method findings**

- **The repo defines the lens precisely.** `design.md` § "Correct, and no more than correct": every mechanism "names the failure it prevents, and that failure must be one Overdrive can actually reach." Before removing, "trace why it was added (the ADR context, the spike finding, the review round, the model counterexample) and confirm the reason is unreal on Overdrive." This is Chesterton's fence stated as a procedure. The aphorism's origin (G. K. Chesterton, *The Thing*, 1929) is from **(memory)** [L]; the repo text is the operative source. [H: repo]
- **"Defends an unreachable state" analysis** is `development.md` § "Ground the premise": name the production call site that produces the state, in `run_server` / `start_alloc` / the action shim with real adapters composed, not a `*_override` or `Sim*`. The GH #248 precedent shows the cost of skipping it. [H: repo]
- **Subtractive review exists to counter ratchets.** `design.md` § "No unrequested scope": "A gate that only hunts for gaps ratchets complexity: each round can add and none removes." "Fix by removal first." [H: repo]
- **External support for subtraction as a reviewer lens is thin.** Anthropic's best-practices page gives the failure case: if you fix every finding from a reviewer told to find problems, "you end up with extra abstraction layers and tests for cases that can't happen" (W2). That is evidence for why an explicit subtractive lens must exist and why the other lenses must not be allowed to add scope. [M]
- **Detection techniques** the lens should apply (all repo-defined): dead code after a deletion pass (`development.md` § "Deletion discipline": delete code and its tests in one commit; do not `cfg(test)`-gate, `allow(dead_code)`, or repurpose tests), duplicated classifiers (`rust.md` § "A key prefix and its record classifier are ONE SSOT"), test-only seams in production (`development.md` § "Production code is not shaped by simulation"), narration and process labels in code (`domain-naming.md`: no roadmap step IDs in names or logs), aspirational docs (`rust.md` § "Documentation"). [H: repo]
- **Static tooling that finds the same classes** (rustc `dead_code`, `unused_*`, clippy) is already in the quality gate; the subtractive agent should not re-report what the compiler warns about, because `development.md` § "Deletion discipline" treats those warnings as the signal to delete more. [M]

### 3.3 Bug hunter

**Method findings**

- **Trace-per-finding is already the repo requirement**: "Each finding gives a trace: inputs or interleaving, the line-by-line path, and the wrong result. A finding without a trace is a hypothesis. The reviewer may confirm it with a scoped test run." (`development.md` § "Every code review round runs five reviewers"). [H: repo]
- **Why traces matter, from the LLM literature.** SecLLMHolmes: models gave inconsistent answers on identical input, "their reasoning was often incorrect or did not reflect how they reached their answers", and renaming functions or variables flipped answers in 26% of cases for PaLM 2 and 17% for GPT-4 (W8). PrimeVul: a model scoring 68.26% F1 on BigVul scored 3.09% F1 on PrimeVul, and in the strictest settings even GPT-3.5/GPT-4 were "akin to random guessing" (W5). These studies test vulnerability detection with older models, so absolute numbers do not transfer to current review agents. What transfers is that unsupported verdicts are unreliable. [M: two independent primary abstracts]
- **Self-reflection does not substitute for evidence.** "LLMs struggle to correct their responses" without external feedback, "in some cases, performance actually gets worse" (W6). Reflexion-style agents appear in CR-Bench's comparison with a single-shot agent, with a noted trade-off: agents built to find all hidden issues "can have a low signal-to-noise ratio" (W9). So the bug hunter's "second look" should be a re-trace against the cited lines or a test, not a request to reconsider. [M]
- **Systematic enumeration methods** (interleaving enumeration for check-and-act, error-path and cancellation-path walks, resource-lifecycle tracing from acquire to every exit, boundary values, differential reasoning against the prior commit) are standard practice **(memory)** [L]. The repo converts each into rules the agent can cite, listed in Section 5.3.
- **Cancellation safety is a documented, enumerable property** in tokio: "it must be a no-op to drop that future and recreate it." Cancel-safe: `mpsc::Receiver::recv`, `TcpListener::accept`, `read`/`write` (not `_exact`/`_all`). Not cancel-safe, loses data: `read_exact`, `read_to_end`, `write_all`. Not cancel-safe, loses queue position: `Mutex::lock`, `RwLock::read/write`, `Semaphore::acquire`, `Notify::notified`. "Cancellation only happens at `.await` points" (W12). The repo adds `JoinHandle::abort()` is never the shutdown mechanism and no locks across `.await` (`rust.md` § "Concurrency & async"). [H: tokio docs plus repo]
- **Rust memory/safety defect classes**: RustSec uses ten categories: code-execution, crypto-failure, denial-of-service, file-disclosure, format-injection, malicious, memory-corruption, memory-exposure, privilege-escalation, thread-safety (W13). The page lists no definitions. Use them as a vocabulary for `defect_class`, not as a checklist. [M]
- **ANSSI Rust guide** (v1.0, June 2020, search results only): LANG-ARITH covers integer overflow, which panics in debug builds and wraps silently in release; LANG-NOPANIC says functions that can panic at runtime should not be used. I could not fetch the `unsafe` chapter. [L: search snippet]
- **Cloud Hypervisor's own bar for Rust code**: "Any known or potential memory corruption is assumed exploitable until and unless proven otherwise." "Mishandling of a memory allocation failure ... is still in scope." Crashes are acceptable; corrupting its own memory is not (W15). [H: primary doc]

**Systems specifics for Overdrive's stack**

- redb/transactional store: transaction-boundary and commit-ordering reasoning is covered by repo rules (fsync-then-memory ordering, `development.md` § "Reconciler I/O" step 7 → 8; boot-validation walks, `rust.md` § "A key prefix and its record classifier"). redb's own durability semantics were not fetched. [L]
- eBPF/aya: repo rules name the verified defect shapes: `bpf_sock_addr.user_port` low-16-NBO (`development.md` § "`bpf_sock_addr.user_port`"), `ptr_at` bounds checks, `XDP_DROP` requires a `DropClass` counter, endianness lockstep. [H: repo]
- vsock/VMM: `CLAUDE.md` § "Vendored components": do not hold a second copy of the VMM's vhost-vsock fd past VMM exit, because the orphan sweep will not run; the launcher passes `--guest-reset-action exit-vmm`. [H: repo, itself citing `vendors/linux`]

### 3.4 Security

**Method findings**

- **STRIDE per trust boundary.** STRIDE is Spoofing, Tampering, Repudiation, Information Disclosure, Denial of Service, Elevation of Privilege, each with a Microsoft definition (W17). Used per boundary, it gives a finite question list. [H: primary doc]
- **Anthropic's security-review prompt is the closest published reviewer design** (W1). Its structure: a "focused security review" that is "not a general code review"; scope limited to "security implications newly added by this PR"; three phases (repository context research, comparative analysis against existing security patterns, vulnerability assessment by tracing "data flow from user inputs to sensitive operations"); a JSON output with `file`, `line`, `severity`, `category`, `description`, `exploit_scenario`, `recommendation`, `confidence`; explicit exclusions (DoS, rate limiting, resource exhaustion, secrets on disk, non-critical input validation); a stated floor of "&gt;80% confident of actual exploitability". The prompt contradicts itself in three places: the rubric admits findings at 0.7-0.8 while the instruction says &gt;80%; "focus on HIGH and MEDIUM only" while LOW is a defined severity; the sample JSON has a trailing comma. [H: direct read]
  - **What Overdrive should take**: diff-scoped, data-flow tracing, `exploit_scenario` field, exclusions stated twice.
  - **What Overdrive must change**: the resource-exhaustion exclusion. In a multi-tenant node where workloads are untrusted (below), one workload exhausting a shared resource is the attack, so it is in scope; exclusions must come from `CLAUDE.md` § "Overdrive runs on its own appliance OS", not from a general web-app prompt. [Interpretation, M]
- **Trust boundaries of comparable VMMs are public and short.**
  - Firecracker: "all vCPU threads are considered to be running malicious code as soon as they have been started"; egress traffic is untrusted; "The host, the API client and the snapshot files a microVM is restored from are trusted"; one microVM per process; jailer plus per-thread seccomp installed "before executing any guest code" (W14). [H]
  - Cloud Hypervisor: guest VM untrusted; disk images untrusted; PCI/vDPA devices untrusted but may reach guest memory; management interfaces (CLI, HTTP API, D-Bus) trusted; migration peers mutually trusted; guest-induced DoS "not hardened", and Rust panics from guest input are treated as self-harm; untrusted file names must be blocked from path traversal; FUSE must withstand TOCTOU; symlink attacks and `/proc` opens are not protected against (W16). [H]
  - Implication: Overdrive's own fork inherits Cloud Hypervisor's "crash is acceptable" stance for guest input at the VMM level, but Overdrive's control plane is a different process. A panic in control-plane code reachable from workload or operator input takes down orchestration for every workload, so panics there are availability defects. [Interpretation, M; ties to `rust.md` "`.expect()` has no place in production library code"]
- **Audits of comparable systems** (all via search snippets; the primary reports were not read):
  - Cilium, Ada Logics for CNCF/OSTIF, Nov-Dec 2022: threat modelling, manual review, fuzzing, supply chain; 22 issues from manual review and new fuzzers; "Cilium is a well-secured project"; OSTIF highlighted a mutex lock in Envoy as most notable (CNCF blog summary, OSTIF). [L: secondary]
  - Kubernetes 2019, Trail of Bits and Atredis, eight components, based on v1.13.4; a kubelet TOCTOU when moving a PID to a manager's cgroup; many findings were hard to fix because of compatibility policy (Kubernetes blog intro, CNCF blog, search snippet). [L]
  - What these give an Overdrive reviewer: TOCTOU around cgroup/PID handling is a known real finding class, which maps to `rust.md` § "Check-and-act must be atomic" and `testing.md` § "Leaked workload cgroups". [Interpretation, M]
- **AI-found vulnerability reports and false positives**: Cloud Hypervisor's policy states "The human making the report is responsible for its contents and for filtering out false positives" and asks reporters to name the tool used (W15). This is the reverse of the burden an orchestrator wants: findings should arrive pre-filtered with an `exploit_scenario`. [M]
- **Data remanence on reuse**: the repo documents cgroup scope reuse (`testing.md` § "Leaked workload cgroups": "production must NOT silently reuse a pre-existing scope — that would cross allocation boundaries") and CIDR/route reuse (§ "Hand-built real-netns fixtures must be route-disjoint"). These are the in-repo remanence precedents. [H: repo]

### 3.5 Performance (does the change do avoidable work on a path that matters)

**Method findings**

- **Hot spots are found by profiling, so a review without a profile has to argue from complexity and cardinality.** The Rust Performance Book: "you also need a way to determine which parts of the program are 'hot' ... and worth modifying", "best done via profiling"; it lists perf, samply, flamegraph, Cachegrind/Callgrind, DHAT, heaptrack and others, and says a release profile needs `debug = "line-tables-only"` to be profiled (W19). The page does not say "measure before optimising" in those words; the rule is read from the first sentence. [M: one primary source, two chapters]
- **USE as a resource checklist, not a measurement.** Gregg: "For every resource, check utilization, saturation, and errors"; he claims it "solves about 80% of server issues with 5% of the effort" (his own estimate, not a study); cautions that averages hide bursts (CPUs at 100% for seconds under a five-minute average of 80% or less) and that the method "will only find certain types of issues – bottlenecks and errors" (W20). For a diff reviewer the useful part is the resource list: for each resource the diff touches (CPU, memory, disk and fsync, network and vsock, locks, queues, BPF verifier budget), is there a bound, a queue, and an error signal? [M]
- **Complexity on realistic cardinality** (is the loop over N items, and what is N on a real node?) is standard practice **(memory)** [L]. Overdrive gives the lens real cardinality sources: workload matrices in `benchmarks/catalogue.md` (for example 1,000 names and 8,000 qps for the DNS responder, 30 replicates, 5,000 timed connects per replicate for the connect hook) (W27); map sizes in kernel code (`with_max_entries(4096)` in the `development.md` § aya-rs example); `LABEL_MAX` 253 (`rust.md`). Phase 1 is single-node (project memory), so cardinality arguments must name the node-local count, not a cluster. [M]
- **Blocking in async.** Ryhl: "a good rule of thumb is no more than 10 to 100 microseconds between each `.await`" (the right limit depends on the application); blocking stops the runtime from switching tasks; on a multi-thread runtime blocking tasks can use up every worker, "and the problem may not show up when testing locally"; `spawn_blocking` suits blocking I/O such as file access and is a poor fit for heavy CPU work (W21). Overdrive already bans sync `std::fs` in `async fn` in `adapter-host` crates by a dst-lint scan (`rust.md` § "Concurrency & async": `scan_source_async_fs`), so the lens should not re-report what that gate catches. What the gate does not see: CPU-bound loops, blocking syscalls other than `std::fs`, and a sync helper called from async code. [M-H]
- **Allocations.** The Performance Book: pushing 20 items one at a time costs four allocations (capacities 4, 8, 16, 32) where `with_capacity(20)` costs one; `clone` of a value holding heap memory "typically involves additional allocations"; DHAT "precisely identifies hot allocation sites and their allocation rates"; its rustc experience is that about 10 fewer allocations per million instructions gave roughly 1% (a compiler workload, not transferable as a number) (W19). `rust.md` § "Pre-size collections" matches and sets the limit that matters for a reviewer: do not invent a magic capacity, and do not flag cold, tiny, one-shot buffers. A lens that flags every `Vec::new()` is noise. [H: two sources agree]
- **Reconciler and store hot paths** have written budgets: steady-state reconcile "pays zero disk reads" (view from the in-memory map; redb touched only on write-through and cold boot); one fsync per evaluation on write-through, ordered before the in-memory insert; the tick cadence defaults to 100 ms; a resync pass every 30 s enumerates each reconciler's managed targets (`development.md` § "Reconciler I/O"). A hydrate body that scans a whole key prefix per target on every tick is a candidate quadratic shape. This is interpretation from the rule text; no in-repo instance was searched for. [M]
- **Durability is correctness, not tuning.** redb: `Durability::Immediate` commits "are guaranteed to be persistent as soon as `WriteTransaction::commit` returns"; `Durability::None` commits "will not be persisted to disk unless followed by a commit with `Durability::Immediate`"; the page states no cost (W23). The fsync-before-dispatch ordering in `development.md` is load-bearing (the `WriteThroughOrdering` invariant). A performance finding that proposes weakening durability changes a correctness contract and routes to the architect, never to the crafter as a speed-up. That fsync costs time is common knowledge **(memory)** [L]. [M]
- **Serialisation.** `rust.md` § "Allocation strategy": rkyv for hot-path reads of durable data (IntentStore rows, Raft entries, observation payloads) and serde for external wire formats and small cold reads; `View` is CBOR by design (ADR-0035/0036). A finding is "hot-path read of durable data decoded through serde where the rule says rkyv", with the call frequency named. [H: repo]
- **Unbounded queues.** tokio: an unbounded channel "has an infinite capacity, so the `send` method will always complete immediately"; a bounded channel "provides backpressure" (W25). The page says nothing about memory growth, so the memory claim is an inference. Ownership of this class is split by who supplies the load (Section 7). [M]
- **BPF cost has two measured gates and a source limit.** The verifier's complexity limit is `BPF_COMPLEXITY_LIMIT_INSNS 1000000` in the vendored `include/linux/bpf.h:2259` (tag not re-checked against `v7.0` in this session); the verifier "does not actually walk all possible paths" and prunes states already seen (W26), so source line count is not evidence of verifier cost; only `verified_insns` is. Overdrive's gates read it: `cargo verifier-regress` fails on more than 5% growth over baseline and on approach to the ceiling; `xdp-perf` fails on 5% pps or 10% p99 relative change, never on absolute numbers (`testing.md` Tier 4); programs target at most 50% of the ceiling (`development.md` § "Testing tier mapping"). Because those gates are mechanical, the lens adds only reasoning the gates cannot do before the run: per-packet map lookups (chained `HASH_OF_MAPS` costs two lookups), `#[inline(always)]` expansion at each call site ("deep call graphs explode the verifier's instruction budget", `development.md`), unbounded loops. [M-H]
- **VM and boot cost.** Firecracker publishes `<= 125 ms` from `InstanceStart` to guest `/sbin/init` and `<= 5 MiB` VMM overhead for 1 vCPU and 128 MiB, and states the conditions (serial console disabled, minimal kernel and root filesystem, named metal instance types, hyperthreading off); it notes vsock connections can exceed the overhead figure (W24). The lesson for review is that a boot or overhead figure is meaningless without its measurement conditions. Overdrive's own precedent: native stop latency of 12,020 ms for a healthy Service was partitioned into 0.119 ms of writes, a deliberate 2,002 ms wait, and a 10,017 ms terminate call that ended in SIGKILL; the investigation used process-traced native runs and records the untraced boot at about 1.13 s (`docs/analysis/root-cause-analysis-vm-lifecycle-latency-283.md`, headings and result paragraph read). Wait and grace deadlines on the lifecycle path are therefore a reachable performance class in this repo, and the finding was made by measurement, not by reading code. [M]
- **Benchmarks are a separate artifact with strict rules.** `testing.md` § "Classify external execution": a benchmark answers "how fast, how much, or how variable"; it runs through `cargo xtask metal run --benchmark <family>`; no per-crate integration test asserts percentile, latency or throughput; "Do not resolve the mix by adding a lane". `benchmarks/methodology.md` (W27): exclusive admission for the whole run, release build required, host pinned to listed settings, at least 9 replicates per arm, an A/A control, bootstrap interval and a permutation test, verdict "distinguishable" only when the interval excludes zero and the point estimate exceeds the A/A bound. Five families exist: `cgroup-connect-hook`, `vm-lifecycle`, `dns-responder`, `mtls-path`, `guest-flow-forwarding`. A benchmark is not a test, so a reviewer must not ask for a timing assertion, and the adversarial lens flags one if it appears. [H: repo]
- **Design-time budgets**: `design.md` § "No unrequested scope": "A design states the hot-path performance budget of what it adds and the validation budget"; § "Choose kernel or userspace by evidence" and § "Benchmark competing approaches with a spike" require numbers for the loser. A budget pinned in the design is a contract the adversarial lens can check; a budget the design never stated is not, and the performance lens can only ask the architect to state one. [H: repo]

**LLM evidence for performance review (thin)**

- **Optimisation, not review.** PIE: more than 77,000 pairs of competitive C++ submissions with unit tests, evaluated on the gem5 full-system simulator "which avoids the measurement noise of commodity hardware"; the best combination reached a mean speedup of 6.86 with eight generations against 3.66 for average human edits (W22, abstract). This shows models can produce faster code when a test-and-measure loop exists; it says nothing about reviewing someone else's diff. [M]
- **Execution feedback is the common ingredient.** PerfCodeGen refines for correctness, then feeds the slowest unit test back to the model (search snippet). SWE-Perf has 140 instances over nine Python projects and reports "a substantial gap" to expert developers; SWE-fficiency has 498 tasks and top agents below 0.23 of the expert speedup, which its authors attribute to trouble localising optimisation opportunities and keeping edits correct (search summaries). Localising the hot spot is the first step of this lens, and it is where the agents in those benchmarks are reported weakest. That reading is inference. [L: snippets and summaries]
- **No study of false-positive rate for performance review comments.** CR-Bench counts performance regressions among its defects but I found no performance-specific result; a dev.to post with 54 pull requests is anecdotal and not used. [L]
- **Tool access.** The consistent finding across Sections 3.3 and 3.5 is that external evidence beats self-reflection (W6, W11). For performance the external evidence is a measurement. Section 5.5 recommends against giving the lens benchmark access, for repo-specific cost reasons stated there.

### 3.6 Cross-cutting: LLM review-agent effectiveness

| Question | Evidence | Confidence |
|---|---|---|
| Single-lens vs multi-lens prompts | No controlled study found. Indirect: Anthropic's security prompt is single-lens and narrow (W1); the `code-review` plugin reportedly runs four parallel agents with a 0-100 score and an 80 default threshold (marketplace and deepwiki summaries; command file not fetched); Anthropic's multi-agent research system required subagents to have "an objective, an output format, guidance on the tools and sources to use, and clear task boundaries", and vague delegation caused duplicated work (W3). The repo's claim that "a single reviewer covering every concern drifts toward its strongest lens" (`development.md`) is an assertion, not a cited result. | Low-Medium |
| Traces/evidence required per finding | W10/W11: explanation-heavy prompts raise misjudgment of correct code, but W11's mitigation checks the claim against tests. W1 requires `exploit_scenario`. No study fetched compares trace-required vs not. | Medium for "external check beats self-reflection"; Low for "trace-required prompt reduces false positives" |
| Checked-clean areas | No source found. Rationale is indirect: reviewers "will always find something" (W2); a clean-area list gives the orchestrator evidence the lens ran and a way to permit an empty result. | Low |
| False-positive control | Confidence floor (W1, &gt;80%, but the rubric admits 0.7); exclusion lists (W1); learned rules from reactions and replies, with rules disabled on negative signal (W4: 110,000+ repos, 44,000+ rules); a verifier that scores groundedness (HalluJudge, snippet: precision/recall/F1 0.85 on its direct and tree-of-thought strategies, 67% alignment with developer preference). | Medium (vendor self-report for W4) |
| Metric hygiene | CR-Bench: measuring only resolution rate "can hide" a poor signal-to-noise ratio (W9). Cursor's 78.13% resolution rate is measured with an LLM judge on public repos only (W4), and 52% of flagged bugs were resolved at launch, which Cursor treats as the rest being false positives. Do not adopt "resolved findings / total findings" as the quality measure without human audit. | Medium |
| Model choice and cost | Multi-agent systems use "about 15x" the tokens of chat; token use explained about 80% of BrowseComp variance; Opus-lead/Sonnet-subagents beat single-agent Opus by 90.2% on an internal research eval (W3). Anthropic says a fresh subagent "can end up *slower*" because it must gather context, and Haiku suits simple jobs (W2). No source compares Sonnet to Opus on review precision. | Medium for cost; Low for tier choice |
| Read-only vs tool-using | W2: "a reviewer that can read but not edit" with `tools: Read, Grep, Glob`, enforced by Claude Code, not by prompt. Anthropic also says verification by running the work "catches the kind of problem that tests and typechecks miss." The repo permits the bug hunter "a scoped test run." | Medium |
| Preventing invented scope | W2 "skip style"; W1 "newly added by this PR" and "Do not comment on existing security concerns"; repo `design.md` § "No unrequested scope" (agents propose, the user adds). | Medium-High |
| Performance review by LLM | No study of an LLM reviewing a diff for performance defects found. Related work optimises code with test or simulator feedback (W22; PerfCodeGen, SWE-Perf, SWE-fficiency by snippet) and reports weak localisation of hot spots in repository-level tasks. See 3.5. | Low |
| Industrial precedent | AutoCommenter (Google) reports an LLM system enforcing coding best practices at industrial scale was "feasible" with "a positive impact on the developer workflow" (W7, abstract; no numbers). | Low |

---

## 4. The existing nWave reviewer: the adversarial lens as-is, the other lenses with their own shape

Read: `~/.claude/agents/nw/nw-software-crafter-reviewer.md` (first 130 lines). Grepped: model and tools of all 20 nw reviewers.

`nw-software-crafter-reviewer` is the adversarial lens. Its question — is this faithful to the design and honestly tested? — is the one `development.md` § "Every code review round runs five reviewers" assigns to that lens, and the Overdrive-specific checks the lens needs (design fidelity, `CLAUDE.md` § "Implement to the design"; vertical slices, § "Build vertical slices"; `should_panic` RED scaffolds and the seven-item Quint conformance checklist, `testing.md`; ground the premise, `development.md`) are carried by `CLAUDE.md` and `.claude/rules/*`, which every subagent receives. A project-local adversarial definition would restate them. Two properties of the agent differ from the shared contract in Section 6, and both are resolved when the orchestrator dispatches it:

| nw reviewer property | Resolution | Repo basis |
|---|---|---|
| `model: haiku` in its frontmatter; the description says "Runs on Haiku for cost efficiency" | Dispatch-time override: the orchestrator passes `model: sonnet`. Repo default for subagents is `sonnet`, passed explicitly; Haiku is for collecting files or checking links (W2) | Project memory directive; W2 |
| Verdict YAML (`APPROVED / NEEDS_REVISION / REJECTED`) with `defects[]` (`severity`, `location`, `description`, `suggestion`) | The orchestrator reads `defects[]`, not the verdict, and routes each defect by owner (production code → crafter, test or conformance driver → acceptance designer, contract gap → architect). Other lenses that need the adversarial lens's confirmation name it as `also_check: [adversarial]`; the orchestrator matches on `location` | `development.md` § "Every code review round runs five reviewers" (owner routing) |

The four project-local lenses (subtractive, bug hunter, security, performance) keep the shape in Sections 5 to 8 and do not adopt the following from the nw reviewer:

| nw reviewer behaviour | Why the four project-local lenses differ | Repo basis |
|---|---|---|
| Multi-dimension checklist (test budget, phase validation, G1-G9 gates, RPP smells, contract shape, hexagonal compliance) in one agent | One lens per agent | `development.md` § "Every code review round runs five reviewers" |
| Verdict under "zero defect tolerance" | These lenses return findings, never a verdict; a verdict from a model told to find defects is biased toward rejection (W2). "LGTM that lists no checked areas" is a named symptom | `development.md` same section |
| Quantitative gates tied to a methodology (`2 x behaviors` test budget, 5-phase log) | Mutation testing and DES phase accounting are separate gates; test honesty is the adversarial lens's judgement, not a count these lenses make | `CLAUDE.md` § "Mutation Testing Strategy" |
| `defects[].suggestion: <how to fix>` on every defect | Findings route to owners who fix; a reviewer-written fix adds scope and, per W10/W11, proposed corrections raise misjudgment. These lenses use `fix_direction` limited to "remove / narrow / pin the contract / add test of X" | `design.md` § "No unrequested scope" |
| `Task` tool included on most | A reviewer that spawns sub-reviewers multiplies cost (about 15x, W3) and blurs lens boundaries | W3 |
| Loads multiple skills at startup | Lens knowledge lives in the agent body plus named repo rules the agent reads | `quint-modeler.md` house shape |
| No performance dimension in the part read (first 130 lines of `nw-software-crafter-reviewer`); its other dimensions mix in cost-like concerns only as test budgets | The performance lens does not inherit numeric gates (test budgets, kill rates) as "performance"; its evidence is cardinality and counts, or a retained benchmark record. The remaining nw reviewer bodies were not read | `testing.md` § "Classify external execution" |

---

## 5. Recommended method and checklist per reviewer

Every item cites the rule it rests on. Items marked (proposal) are not in a repo rule today.

**Read broadly, file narrowly (all lenses).** The diff is the input artifact, not the boundary of what a lens reads. Before its own method, each lens reads, for everything the change touches: the callers of each changed function (Grep for call sites), the functions and traits it calls, the owners of any state it reads or writes, and the pinned design (ADR, feature-delta, roadmap step). This is W1's repository-context research phase and its data-flow trace through untouched code. What a lens files is narrower: a finding may sit outside the diff only when its trace starts from a changed line — the change newly makes the defect reachable or newly breaks an unedited caller or callee. A pre-existing defect the change does not make reachable is not filed; it is one line in `not_checked` (W1 "newly added by this PR"; `design.md` § "No unrequested scope"). Each lens names the callers and callees it read in `checked_clean`; a review that names none read only the hunk.

### 5.1 Adversarial

**Run by**: `nw-software-crafter-reviewer`, dispatched with `model: sonnet` (Section 4). The checklist below is the reference list of what the lens checks; each item is already carried by `CLAUDE.md` or `.claude/rules/*`, which the agent receives, so no project-local agent restates it.

**Method**: claim-to-evidence matrix. (1) List the contract clauses the slice claims to implement (ADR decision, feature-delta interface contract, roadmap acceptance criterion). (2) For each, find the production code line that realises it and the test that would fail if it did not. (3) List every new public item in the diff and find its row in the design. Anything without a row is invented surface.

Checklist:
1. New `pub` method, type, variant, trait, parameter, port, wire field, config or CLI surface not pinned by the design. `CLAUDE.md` § "Implement to the design".
2. Contract meaning drift: an existing field or state used with a new meaning (`design.md` § "Preserve the meaning and ownership of existing states"; `Lifecycle Gate Ownership`).
3. Behaviour reachable only from a test: hand-installed rule, bound socket, programmed map, supplied address that `serve` + `deploy` do not supply. `CLAUDE.md` § "Build vertical slices through production entry points".
4. Component stood up in `run_server`/`start_alloc` that no production path feeds. Same section, "Symptoms".
5. Test honesty: asserts on the behaviour rather than on reachability of a branch (`testing.md` § "Assertion rules"); `#[should_panic(expected=...)]` names a semantic RED; no zero-assertion, tautological, or fully mocked system-under-test. Name one single-line production edit per new test that the test would not catch.
6. Conformance drivers: the seven-item checklist in `testing.md` § "Quint conformance" (owner held as a field; every handler calls an owner port; `from_driver` reads only pinned accessors; named `#[quint_test]` runs plus `#[quint_run]`; no `quint` CLI). `cargo xtask conformance-lint` covers items 1, 3, 5, 6, 7 syntactically; the lens judges whether a non-empty handler calls the right port.
7. Test lane violations: test spawns the `overdrive` binary; cohort or percentile assertion; missing placement declaration; integration test not gated. `testing.md` §§ "Classify external execution", "Test placement", "Integration vs unit gating".
8. Evidence claims: a spike or verification record cited as test coverage (`spike.md` § "Spike evidence is not coverage"); an EDD `satisfied` set by the author (`verification.md` § Enforcement).
9. Deferral language or a scope limitation with no real issue number. `CLAUDE.md` § "Deferrals require GitHub issues"; the agent flags it and does not create an issue.
10. Production code shaped for a `Sim*` adapter (`development.md` § "Production code is not shaped by simulation"). Shared with the subtractive lens; see Section 7.
11. Roadmap step IDs in new names, selectors, or log messages (`domain-naming.md`).

**Do not**: ask for a mutation gate; ask for a new test lane; propose new API; file a pre-existing divergence the change does not touch or make reachable (read it to judge the change; record it in `not_checked`).

### 5.2 Subtractive

**Method**: for each added or touched mechanism, answer four questions and record the answers: (a) which reachable production failure does it prevent, and which production call site produces that failure (`development.md` § "Ground the premise")? (b) does a kernel, the type system, another component, or boot reclamation already give the same guarantee? (c) what is the simplest correct alternative? (d) why was it added (ADR, spike, review round, model counterexample) and is that reason real on Overdrive? Only after (d) may the agent propose removal.

Checklist:
1. Defends a state only a test seam produces (`*_override`, `Sim*`, composition gate off). `development.md` § "Ground the premise".
2. Defends an actor the appliance rules out: foreign software mutating nft/routes/BPF, root compromise, an operator repairing by hand. `CLAUDE.md` § "Overdrive runs on its own appliance OS".
3. Defends another VMM build or probes for a stock Cloud Hypervisor. `CLAUDE.md` § "Vendored components".
4. Timer, poll, or retry where the kernel offers an event. `design.md` § "Correct, and no more than correct".
5. Production-only or test-only seams: a flag, enum variant, config surface or fault seam whose only producer is a test (`design.md` § "No unrequested scope", symptoms).
6. Code unused after the change that was `cfg(test)`-gated, `allow(dead_code)`-annotated, or has its tests rewritten to keep it. `development.md` § "Deletion discipline".
7. Same scan-classify-decode loop or hand-enumerated skip list in two places (`rust.md` § "A key prefix and its record classifier").
8. Test support wider than the tests use; duplicated fixtures; a test that duplicates a lower-tier test's claim. `testing.md` § "Classify external execution" ("A mixed test is split").
9. Process narration, review history, "amended"/"resolved by" prose, or step IDs in code, comments, ADR text before the decision is operative (`design.md` § "Do not manufacture amendment history"; `domain-naming.md`).
10. Aspirational documentation (`rust.md` § "Documentation").
11. Fallback, "best effort", or "treat any failure as X" rules (`design.md` § "Design the correct mechanism"): report as a mechanism that removal of the unobservable fact would eliminate, and hand to the architect.

**Veto**: any removal proposal touching validation, authorization, key or secret handling, cleanup on an error path, or an atomic claim goes to the orchestrator marked `needs_cross_lens: [security, bug_hunter]` and is not acted on until one of them confirms.

**Do not**: re-report compiler or clippy `dead_code` warnings as findings; propose a new abstraction as a "simplification"; remove a mechanism whose reason was not traced, or whose dependents outside the diff (callers, tests, conformance drivers, other reconcilers) were not read; file a pre-existing mechanism the change neither touches nor makes redundant (one line in `not_checked`).

### 5.3 Bug hunter

**Method**: for each changed function, write down its inputs and its postcondition from the design or docstring, then run four walks and record each as a one-line entry in `checked_clean` or a finding with a trace.
1. **Interleaving walk**: for every shared structure (set, map, cell, lock, claim, file, kernel object) list the two or more actors that can touch it between two statements.
2. **Failure-path walk**: for every `?`, `Err`, early return and panic, list what was already acquired and who releases it.
3. **Cancellation walk**: for every `.await`, ask what a drop at that point leaves half-done (W12 defines the test).
4. **Boundary and restart walk**: empty, one, max, off-by-one, overflow, truncated persisted data, state left by a crash between two sub-steps, state after restart.

Plus a differential step: compare against the pre-change behaviour on the same inputs (regressions in existing behaviour are in the lens's table).

Checklist, each with its repo rule:
1. Check-and-act split (`contains` then `insert`; `exists()` then `create`; two lock acquisitions); discarded `insert`/`set`/`remove`/`compare_exchange` return. `rust.md` § "Check-and-act must be atomic".
2. Lock held across `.await`; `abort()` as shutdown on blocking work with no cooperative flag; detached `spawn` standing in for an async effect whose name promises completion. `rust.md` § "Concurrency & async".
3. Cancel safety of every `select!` branch and dropped future (tokio list in W12). Also `reconcilers.md` § "Superseded in-flight work runs to its bound": a dropped future mid-I/O is a finding.
4. Absorbed errors: `.unwrap_or_default()`, `.ok()`, `let _ =` on a fallible boundary read or fixture setup; typed errors flattened to `Internal(String)` at a composition boundary. `rust.md` § "Errors"; `debugging.md` § 8.
5. Panics on persisted or external data: direct byte indexing (`bytes[0]`), `.expect()` in library code, arithmetic that panics in debug and wraps in release (ANSSI LANG-ARITH, L). `rust.md` § "Safe byte-slice access".
6. Reconciler defects: a View field used as the diff or stamped on emit and consulted for "effect in place"; impure work in `reconcile`; a managed-target method that lists one observation family; interest declared in a row kind the reconciler authors (busy loop); split restart budget. `reconcilers.md` §§ "Symptoms during review", "Single restart authority".
7. Persisted derived state (`next_attempt_at`, `expires_at`); an occurrence-bearing event inferred from a convergent record. `development.md` §§ "Persist inputs, not derived state", "A convergent record cannot answer 'did it happen'".
8. Ordering: fsync-then-memory (View write-through before in-memory insert); `HashMap` iteration order in a `core` path (`rust.md` § "Ordered-collection choice").
9. Truncation that collapses two ids (`rust.md` § "One shared length ceiling for label-shaped ids").
10. Resource lifecycle on every exit: netns, veth, cgroup scope, nft table, BPF link and pin, vsock fd copies (`CLAUDE.md` § "Vendored components": no claim-holder copy of the vhost-vsock fd past VMM exit), run directories; converge-on-boot over partial state (`reconcilers.md` Bar 1). Leaks after crash are in scope because there is no operator to repair them.
11. eBPF/aya: `user_port` low-16-NBO read/write; `ptr_at` bounds; `XDP_DROP` without `DropClass`; endianness lockstep (`development.md` § "aya-rs XDP / TC kernel-side patterns").
12. Mesh/east-west: an egress test dialer speaking TLS where it must speak plaintext (`CLAUDE.md` § "East-west mTLS tests").
13. Workflow bodies reading the clock, network or RNG outside `ctx`; unbounded loops (`workflows.md`).

**Confirmation**: a finding is `confirmed` only when the agent re-traced the cited lines a second time with fresh inputs, or ran an existing test that fails. A test run goes through `cargo xtask lima run --` or `cargo xtask metal run --` (hooks block bare `cargo nextest run`; `testing.md` § "Running tests"). Proposed new tests are described in the finding, not written.

**Do not**: report style, naming, or design disagreements; report a hypothesis as a bug; file a pre-existing defect the change does not make reachable (one line in `not_checked`). A defect outside the diff is filed when its trace starts from a changed line — an unedited caller whose assumption the change breaks is the common case, which is why the callers are read first.

### 5.4 Security

**Method**: (1) Enumerate trust boundaries the diff touches. (2) For each boundary, ask the six STRIDE questions (W17) of the diff, and for each threat name the attacker, what they control, and what they reach. (3) Trace each attacker-controlled input from the boundary to its first sensitive operation (W1 phase 3). (4) Check what a failing Overdrive component leaves behind for the next workload.

**Overdrive trust boundaries** (from `CLAUDE.md` and the vendored-VMM docs):

| Boundary | Attacker | Controls | Repo basis |
|---|---|---|---|
| Workload / guest → host (vsock, virtio devices, console, guest-supplied files and images) | A hostile workload | Bytes, timing, volume, guest reset, guest-chosen sizes | Cloud Hypervisor threat model (W16): guest and disk images untrusted; `CLAUDE.md` § "Vendored components" (guest reset, vsock) |
| Workload ↔ workload on one node | A hostile neighbour | Shared resources: CIDRs, routes, cgroups, CIDs, map capacity, ports | `testing.md` §§ "Leaked workload cgroups", "route-disjoint" |
| Network peer → node (east-west mTLS, gossip once present) | A peer inside or outside the mesh | Wire bytes, identity claims | `CLAUDE.md` §§ "Workload identity model", "East-west mTLS tests" |
| Operator API / CLI (mTLS HTTPS) | An unauthenticated client; an authenticated operator exceeding scope | Request bodies, paths, headers | `CLAUDE.md` § "Two distinct certificate authorities" (operator CA is separate from the workload CA) |
| Persisted and replicated data (redb intent store, observation rows, workflow journal, rkyv blobs) | A peer that writes rows; corruption after crash | Decoded structure | `development.md` § "rkyv schema evolution" (intent refuses, observation log-and-skip) |
| Overdrive's own failures | A crash, a bug in one component leaving another's state partial | Partial state, stale pins | `CLAUDE.md` § "Overdrive runs on its own appliance OS": "Do design for Overdrive's own failures" |

**Out of scope, per `CLAUDE.md`**: foreign software mutating nft/BPF/routes/cgroups; root compromise; operator-shell attacks (no shell exists); recovery paths that defend only such actors. A finding that needs one of these is dropped, not downgraded.

Checklist:
1. Untrusted-input validation at each boundary: sizes, counts, lengths, paths, ids; guest-supplied lengths in any host-side parse; path traversal and symlink handling in file operations (CH: untrusted file names, symlinks, `/proc` (W16)); `create_new` over `exists()`+`create` (`rust.md` § "Check-and-act").
2. Authentication and authorization: operator-CA vs workload-CA confusion; an endpoint reachable without the operator client cert; scope checks on workload-mutating verbs; SPIFFE identity pinned where the design says (`CLAUDE.md` § "Two distinct certificate authorities").
3. Secrets and key material: `SvidMaterial` (`leaf_key`), KEK, CA root never in logs, error strings, persisted rows, or `Debug` output; the audit row carries facts only (`CLAUDE.md` § "Workload identity model"). Check typed errors for `Display` that interpolates secret-bearing fields (`rust.md` § "Errors").
4. Workloads hold nothing: any code that hands a workload cert or key contradicts the model.
5. Resource exhaustion by one workload or one caller against shared capacity (maps, CIDs, address pools, log volume, journal size, per-request memory), with a bound on the amplification. Only when the attacker is an untrusted workload, peer or operator-API client; an Overdrive component's own leak is the bug hunter's.
6. Cleanup that leaves state reachable by another workload (cgroup scope reuse, route/CIDR reuse, stale BPF pins, run directories, vsock CIDs) on every exit, including crash. `testing.md` §§ "Leaked workload cgroups", "route-disjoint".
7. `unsafe` and FFI: each `unsafe` block carries a `// SAFETY:` argument that the diff supports; raw pointer arithmetic in userspace map handles; aya-ebpf `ptr_at` discipline; panics across FFI. (Rust unsafe-code-guidelines were not fetched; see gaps.)
8. Deserialisation of persisted or replicated data: validated rkyv access, unknown envelope handling by layer (`development.md` § "rkyv schema evolution"), safe slice access (`rust.md`).
9. TOCTOU between check and use on kernel objects (K8s kubelet PID/cgroup TOCTOU finding class, L; Cloud Hypervisor FUSE TOCTOU note, W16).
10. Panics reachable from untrusted input in control-plane code (availability of every workload). This is shared with the bug hunter; see Section 7.
11. Weak or missing entropy, non-deterministic hashing used for identity (`rust.md` § "Hashing requires deterministic serialization"; core must use the `Entropy` port).
12. Dependency additions: new crate in the graph for something the workspace already provides (`rust.md` § "Dependencies"); a `RustSec` advisory check is a tooling step outside the agent.

**Required in every finding**: attacker, boundary, what they control, what they reach, consequence, and why the appliance exclusions in `CLAUDE.md` do not apply.

**Do not**: report general-purpose-host hardening, root-compromise recovery, rate limiting in the abstract (W1's exclusion is replaced by item 5's rule), or a pre-existing defect the change does not make reachable (one line in `not_checked`). The path from boundary to sensitive operation is read in full, through untouched code (W1 phase 1 and phase 3); a finding in untouched code is filed when the change newly exposes that sink or newly removes a check the path relied on.

### 5.5 Performance

**Method**: reach times magnitude, argued from complexity or counts, with a measurement requested when the argument cannot settle it.
1. **Classify the path of each changed function by its caller chain from a production entry point** (`serve`, `deploy`, `run_server`, `start_alloc`, the action shim): per-packet or per-connect (BPF programs, mTLS relay, DNS responder), per-evaluation (reconciler `reconcile` and `hydrate_*`, 100 ms tick, 30 s resync), per-request (operator API), lifecycle (launch, stop, boot), or cold one-shot. A cold one-shot path gets no finding. This applies `development.md` § "Ground the premise" to performance: a cost that only a test seam exercises is not a production cost.
2. **Name the cardinality and its source** (a catalogue workload matrix, a map capacity, `LABEL_MAX`, the node-local allocation count). "Large" is not a cardinality.
3. **Count per unit of work**: allocations, syscalls and subprocess launches, fsyncs, lock acquisitions, `.await` points, copies, map lookups. Compare against the unit before the change (differential) or against the budget the design states.
4. **Apply the USE questions** (W20) to each resource the diff touches: is there a bound, a queue, an error signal; can a burst saturate it.
5. **Assign evidence class** (Section 6): complexity argument, count argument, or measurement. Only a measurement or a complexity argument with a named cardinality can reach `likely`.

Checklist, each with its basis:
1. Blocking or CPU-bound work on an async worker that the dst-lint `async fs` scan does not see: a sync helper called from `async fn`, a blocking syscall other than `std::fs`, a long loop with no `.await` (W21; `rust.md` § "Concurrency & async"). Name the longest uninterrupted stretch and the cardinality.
2. Contention: a coarse lock on a per-packet or per-evaluation path; a lock held for a long computation. A lock held across `.await` is the bug hunter's; this lens reports only the added latency a shared lock imposes on many callers.
3. Quadratic or repeated scans: a scan over a key prefix per target per tick; the same blob decoded repeatedly within one evaluation; a nested loop over two collections that both grow with allocation count. Cite `scan_workload_intents` as the single shared scan and ask whether the new site is hot (`rust.md` § "A key prefix and its record classifier").
4. Reconciler budget: a disk read in steady-state `reconcile` or `hydrate_*` where the View map or a read-port serves it; an extra `write_through` fsync beyond the one the contract names; work per tick that scales with all targets instead of the one `target` (`development.md` § "Reconciler I/O"). Not a finding: the single fsync before dispatch, which is load-bearing.
5. Allocation and copy: `clone` of a heap value per item where a borrow works; `format!` or `to_string` building log fields or keys eagerly in a per-event path; `Vec::new()` followed by a bounded loop of known length, on a hot or looped path only; per-iteration scratch that the `Bump` arena pattern fits (`rust.md` § "Allocation strategy", "Lifetime discipline"; W19).
6. Serialisation: serde or JSON decode of durable data on a hot read where the rule says rkyv (`rust.md`); hashing over serde output where rkyv bytes exist is a correctness item for the bug hunter.
7. Unbounded growth on Overdrive's own path: a map, set, channel or log buffer that only grows with allocation or event churn and is never pruned, fed by Overdrive's own component (W25). If a workload, peer or API client chooses the volume, the finding belongs to security.
8. Waits and timers on the lifecycle path: fixed sleeps, grace deadlines, polling intervals, serialised steps that could overlap (precedent: #283, 2,002 ms deliberate wait and a 10,017 ms terminate call). If the right fix is to remove the timer because the kernel offers an event, the finding is subtractive's (item 4 of 5.2); this lens reports waits that are needed but too long or serial.
9. Process launches and shell-outs on a per-allocation or per-event path (`ip`, `nft`, `bpftool`) where a netlink or in-process path exists in the tree; report the launches per allocation, and only when the path is in a catalogue family or a stated budget (project: a subprocess-free veth provisioner and an nft netlink encoder exist in `overdrive-netlink`; read via `rust.md` precedent only).
10. BPF and kernel path: per-packet or per-connect map lookups added; `#[inline(always)]` helper expanded at many call sites; loop bounds; map capacity against the cardinality. Report reasoning that the gates cannot do before the run, and never quote a verifier cost without `verified_insns` (W26; `testing.md` Tier 4). Do not re-report `verifier-regress` or `xdp-perf` outcomes.
11. Data-path copies and syscalls per byte beyond the path the design pins. The chosen mechanism (kernel versus userspace) is not re-argued here; `design.md` § "Choose kernel or userspace by evidence" owns that decision.
12. Memory footprint per workload: state retained per allocation after exit that scales with churn; per-VM host memory added (compare with a stated budget, not with Firecracker's 5 MiB, which is a different VMM and configuration, W24).
13. Missing budget: a hot-path addition whose design states no performance budget. This is `owner: architect`, `defect_class: budget_missing` (`design.md` § "No unrequested scope", cost budgets).
14. Benchmark coverage: if the diff touches a path a catalogue family measures (connect hook, VM lifecycle, DNS responder, mTLS hop, guest flow forwarding), the finding names that family and arm in `request_measurement`.

**Evidence rule**: a performance finding without a complexity or count argument that names its cardinality, or without a measurement that gives command and commit, is a hypothesis and goes under `hypotheses:`. A latency, throughput, or percentile figure is accepted as evidence only from a retained benchmark record produced under `benchmarks/methodology.md` (exclusive, release build, at least 9 replicates, verdict "distinguishable"), or from a cited earlier record at an identified commit, per `debugging.md` § 6 ("Refresh measurements when source changes": a measurement is valid for the source it was taken at). A figure from a local run on a shared or virtualized host is not evidence.

**Tools**: `Read, Grep, Glob`. No `Bash`, no benchmark access (recommendation, not a measured conclusion). Reasons from the repo: a benchmark holds exclusive admission for the whole run so no other Metal run shares the host; it needs a release build, a pinned host configuration and at least 9 replicates per arm (30 in the catalogue families); the `guest-flow-forwarding` run recorded in the catalogue took about 69 s for 30 replicates (run durations of the other families were not read); the benchmark form is not an ordinary run. An unbounded reviewer with that access would also be the "agent adds a test lane or tool unrequested" failure that `design.md` names. The lens returns a `request_measurement` for the orchestrator to put to the user. Counter-consideration: the performance literature in 3.5 says measurement feedback is what makes models effective at performance work; the cost here is user-approved scope, not a technical limit.

**Do not**: report a micro-optimisation off the hot path; ask for a latency or percentile assertion in a test (`testing.md`: that is a benchmark); propose weakening durability or the fsync ordering; re-report the `async fs` scan, `verifier-regress`, `xdp-perf` or clippy results; report `HashMap` iteration order (bug hunter, determinism); re-argue a mechanism the design chose with evidence; recommend rkyv, arenas or pre-sizing as a blanket rule; claim a speed-up in percent without a measurement.

---

## 6. Recommended shared output contract

One YAML document per lens, with a finding list. No verdict field. Rationale: the orchestrator "checks gates, not diffs" and delegates scrutiny (`development.md` § "Delegate code scrutiny"); it acts on findings it can route and dedupe mechanically.

```yaml
lens: adversarial | subtractive | bug_hunter | security | performance   # performance only if the user approves the fifth lens
reviewed:
  diff: <path to the slice diff file the orchestrator supplied>
  base_ref: <sha>
  head_ref: <sha>
  design_refs: [<ADR / feature-delta § / roadmap step>]   # what the lens was told is authoritative
findings:
  - id: <lens-prefix>-<n>                # A-1, S-1, B-1, X-1, P-1 (performance)
    title: <one line, names the defect>
    defect_class: <closed list below>
    severity: blocker | high | medium | low
    confidence: confirmed | likely | hypothesis
    location: {path: <repo path>, line: <n>, symbol: <fn or type>}
    owner: crafter | acceptance_designer | architect | orchestrator
    trace:                               # required for bug_hunter and security; required in short form for the others; for performance the `perf` block carries the argument and `trace` shows the path to the cost
      - step: <input, interleaving, or attacker action>
      - step: <path through cited lines, each as path:line>
      - result: <the wrong outcome, observable>
    rule_cited: <repo rule § or design clause the code violates>   # required for adversarial and subtractive
    attacker: {who, controls, reaches}   # security only
    perf:                                # performance only; all fields required
      path_class: per_packet | per_evaluation | per_request | lifecycle   # cold one-shot is not filed
      entry_path: <production entry point -> ... -> location, as symbols>
      cardinality: {n: <count>, source: <catalogue row, map capacity, const, or ADR envelope>}
      evidence: complexity | count | measurement
      claim: <per-unit cost before and after, in the unit counted (allocations, fsyncs, syscalls, lookups, big-O)>
      measurement: {record: <benchmarks/results/... path>, commit: <sha>, command: <...>}   # only when evidence is measurement
      request_measurement: {family: <catalogue family>, arm: <arm>}   # optional; a proposal, never run by the lens
    fix_direction: remove | narrow | pin_contract | add_test_of | restore_wiring | fix_logic | request_measurement   # one value; no code
    also_check: [<lens names whose confirmation is needed before acting>]
    dedup_key: <path>::<symbol>::<defect_class>
checked_clean:                           # required, non-empty unless the diff has no code
  - area: <what was examined>
    how: <the one-line method: "traced every Err path in fn X to release of Y">
not_checked:                             # required: areas the lens could not examine, and why
  - area: <...>
    reason: <...>
```

**Severity scale** (by consequence, not by lens):

| Level | Meaning | Examples |
|---|---|---|
| blocker | Wrong on a production path in a normal run, or a contract violation that propagates (invented public API, unwired feature, test that cannot fail), or an exploitable boundary break | Check-and-act race that double-starts a workflow; secret in a log; a feature only reachable via a test-installed rule |
| high | Wrong on a reachable failure or restart path, or a leak of shared state across workloads | Resource leak on an error path; panic on persisted data at boot |
| medium | Wrong in a rare reachable path, or a mechanism that defends an unreachable state | Dead recovery path; duplicate classifier |
| low | Cleanup with no behavioural effect | Narration in comments |

**Performance severity** is set by hot-path reach times magnitude, not by the generic scale; a performance finding cannot be `blocker` on a hypothesis. Reach comes from the `path_class` and the `entry_path`; magnitude comes from the `claim` in the counted unit.

| Level | Reach | Magnitude | Example shape |
|---|---|---|---|
| blocker | per-packet, per-connect, or on every deploy or stop | Violates a budget the design pins, or a measured regression a retained record shows as distinguishable from noise; or turns a bounded cost into one that grows with workload count on a production path (quadratic in allocations) | New per-connect map lookup that a design budget excludes; hydrate scanning all workloads per target per tick |
| high | per-evaluation or lifecycle | Complexity class worsens on a named cardinality, or an added fsync, subprocess launch, or blocking stretch with a stated count per unit | Sync helper doing blocking work on an async worker on the tick path; a serial 2 s wait added to stop |
| medium | per-request or rare lifecycle path | Constant-factor extra work with a count, below any pinned budget | `clone` per item in a request handler; extra decode per evaluation |
| low | any | Pre-sizing or borrow that saves allocations on a path with no stated budget | `Vec::new()` before a known-length loop on a looped path |

A claimed percentage or latency without a `measurement` record caps the finding at `medium` and `likely`. A cost on a cold one-shot path is not filed.

**Confidence**: `confirmed` = the lens re-traced the cited lines or a test failed; `likely` = trace complete, one assumption unverified (named in the trace); `hypothesis` = no complete trace. A `hypothesis` is returned only under a separate `hypotheses:` key and is not routed to an owner. This implements "A finding without a trace is a hypothesis" (`development.md`). For the performance lens, `confirmed` requires `evidence: measurement` with a retained record at an identified commit (the lens cannot produce one itself, Section 5.5), so a performance finding from the lens alone is at most `likely`; the orchestrator or user turns it into `confirmed` by approving the `request_measurement`. A performance finding whose `claim` has no named cardinality is a `hypothesis`. Using a numeric 0-100 scale as the plugin does adds false precision; W1's own rubric shows the scale conflicting with its threshold (0.7-0.8 band vs ">80%").

**Adversarial lens output.** The adversarial lens (`nw-software-crafter-reviewer`) does not emit this document; it emits its own verdict YAML with `defects[]` (`severity`, `location`, `description`, `suggestion`). The orchestrator ignores the verdict and routes each defect by the owner rule below, using `location` to match against the other lenses' `dedup_key` and `also_check: [adversarial]` entries. The lens name in `also_check` and in Section 7 stays `adversarial`.

**Owner routing** (from `development.md`): production code defect → `crafter`; test, fixture, or conformance-driver defect → `acceptance_designer`; contract gap, missing pin, ambiguous design → `architect` (including a performance finding whose fix would change a durability, ordering, or mechanism choice, and `budget_missing`; a request to run a benchmark → `orchestrator`, who puts it to the user because a benchmark takes exclusive host admission); deferral language or scope limitation needing an issue → `orchestrator` (surface to the user; the agent never runs `gh issue create`, per `CLAUDE.md` § "Deferrals require GitHub issues").

**`defect_class` closed list** (starting point; names reuse RustSec and repo vocabulary):
`invented_api`, `contract_drift`, `unwired`, `test_vacuous`, `test_theater`, `test_lane_violation`, `scaffold_leftover`, `deferral_untracked`, `dead_code`, `duplicate_logic`, `unreachable_defence`, `test_seam_in_production`, `narration`, `race_check_act`, `lock_across_await`, `cancel_unsafe`, `error_absorbed`, `panic_on_external_data`, `resource_leak`, `ordering_violation`, `derived_state_persisted`, `reconciler_contract`, `wrong_status_or_result`, `overflow_truncation`, `input_validation`, `authz_gap`, `secret_exposure`, `cross_workload_reuse`, `unsafe_unsound`, `resource_exhaustion`, `deserialisation`, `toctou_kernel_object`.

Performance classes (added only with the fifth lens): `blocking_on_async`, `lock_contention`, `quadratic_scan`, `repeated_decode`, `reconciler_hot_path_io`, `avoidable_allocation`, `serde_on_hot_read`, `unbounded_own_growth`, `lifecycle_wait`, `subprocess_on_hot_path`, `bpf_per_packet_cost`, `extra_data_copy`, `footprint_growth`, `budget_missing`, `budget_violated`. `resource_exhaustion` stays the security class (an untrusted party chooses the load); `unbounded_own_growth` is the performance class (Overdrive's own component feeds the growth). `budget_violated` is filed by the adversarial lens when the design pins the budget (Section 7), with `defect_class: budget_violated` and the performance lens as `also_seen_by`.

**Dedup across reviewers**: the orchestrator merges on `dedup_key` equality, mechanically, without reading the diff. On merge: keep the highest severity; set `owner` from the lens that owns the remedy (Section 7); list the other lens in `also_seen_by`. When two findings share `path::symbol` but different `defect_class`, keep both and link with `related`. A fix owner receives one batch per owner.

**SARIF**: SARIF 2.1.0 is an OASIS standard with a `result` object that includes `level`, `kind`, `baselineState` (confirmed by the table of contents, W18); the details of `partialFingerprints` (a stable per-result fingerprint for cross-run matching), `codeFlows` (an ordered trace of locations) and `suppressions` are from **(memory)** [L]. `codeFlows` matches the trace field, and `partialFingerprints` matches `dedup_key`. SARIF's value is tool interchange (GitHub code scanning); Overdrive has no such consumer in this workflow, so a YAML shape that mirrors SARIF's ideas costs less than emitting SARIF. If a code-scanning consumer is wanted later, the mapping is mechanical. [M]

**Existing review-finding schemas compared**: Anthropic security-review JSON (`file`, `line`, `severity`, `category`, `description`, `exploit_scenario`, `recommendation`, `confidence`) (W1) is the closest; Overdrive adds `trace`, `owner`, `defect_class`, `dedup_key`, `checked_clean`, `not_checked`, and drops `recommendation` for `fix_direction`. The nw crafter reviewer's `defects[]` (`severity`, `dimension`, `location`, `description`, `suggestion`) lacks trace, owner, confidence, and dedup; since that agent is the adversarial lens, the orchestrator supplies owner and dedup when it routes those defects (above). [H: direct reads]

---

## 7. Lens-boundary rules

Principle: the owner is decided by the question the finding answers and by who fixes it, not by the topic. Each finding has exactly one primary lens. A second lens that sees the same location adds `also_seen_by`; it does not file a duplicate. The lens named "adversarial" below is run by `nw-software-crafter-reviewer` (Section 4); the boundary rules name the lens, not the agent.

| Overlap | Rule | Primary | Secondary |
|---|---|---|---|
| Unwired code | New code the design says a production path must reach, with no such path → adversarial (`restore_wiring`). Code that was reached before and is now unreachable after the change → subtractive (`remove`) | adversarial / subtractive | the other |
| Test quality | The test fails to prove the claim (vacuous, theater, tautology, asserts reachability, `should_panic` with a placeholder) → adversarial. The test is redundant, over-wide, or defends an unreachable state → subtractive | adversarial / subtractive | |
| Production code shaped by a `Sim*` | Violates the written contract → adversarial; if the shape is also removable dead weight in production → subtractive reports removal and cites the adversarial finding | adversarial | subtractive |
| Contract violated vs wrong behaviour | Code diverges from a pinned contract or invents surface → adversarial. Code conforms to the contract (or no contract applies) and does the wrong thing on a concrete input → bug hunter | by clause | |
| Panic on external data | Triggered only by Overdrive's own persisted state or internal call → bug hunter. Triggered by a workload, peer, or operator-API caller who chooses the input → security (attacker named) | by attacker | bug hunter |
| Resource exhaustion and leaks | An untrusted party causes the growth or amplification → security. Overdrive's own failure or cancellation path leaves the resource behind → bug hunter. Cleanup that leaves state readable by another workload → security (remanence) with the leak as `related` bug hunter finding | by cause | |
| Race / TOCTOU | A check-and-act gap with no attacker choice → bug hunter. The gap lets an attacker swap the target between check and use (path, cgroup, PID, symlink) → security | by attacker | bug hunter |
| Removal of a check or cleanup | Subtractive proposes only; `also_check: [security, bug_hunter]` blocks action until confirmed | subtractive | security / bug hunter |
| Error handling | Absorbed or flattened error with a wrong downstream result → bug hunter. The error text leaks a secret → security | by consequence | |
| Deferral / scope limitation without an issue | Adversarial flags it; the orchestrator surfaces to the user. Not a bug or security finding | adversarial | |
| Mechanism with no unreachable-failure justification | Subtractive. The adversarial lens does not re-report it unless it is also invented API | subtractive | |
| Design gap (a contract is silent) | Whichever lens hits it files `owner: architect`; the adversarial lens does not fill the gap | the lens that hit it | |
| Slow vs stuck (performance lens only) | The code makes progress but takes avoidable time, work or memory on a path that matters → performance. The code never completes, deadlocks, livelocks, loses a wakeup, or violates cancellation safety → bug hunter. A lock held across `.await` is the bug hunter's; the latency a shared lock imposes on many callers is performance's | by outcome | |
| Resource growth (performance lens only) | An untrusted workload, peer or API client chooses the volume → security (`resource_exhaustion`). Overdrive's own component feeds growth that is never pruned → performance (`unbounded_own_growth`) when the cost is steady-state footprint or latency; bug hunter when a failure or cancellation path leaves the resource behind (`resource_leak`) | by cause | |
| Redundant work (performance lens only) | The work can be removed because no reachable failure needs it → subtractive (`remove`). The work is needed but done in a costly way (a scan, a copy, a serial wait) → performance. A fixed timer where the kernel offers an event → subtractive; a needed wait that is too long or serial → performance | by remedy | |
| Stated performance budget (performance lens only) | The design pins a number (ADR, feature-delta hot-path budget) and the diff exceeds it → adversarial (`budget_violated`, a contract divergence). The design pins none for a hot-path addition → performance files `budget_missing` with `owner: architect`. The code is within any pinned budget but wasteful → performance | adversarial / performance | the other |
| Performance claim in a test | A test asserting latency, throughput or percentile figures, or a cohort in a normal lane → adversarial (`test_lane_violation`, `testing.md`). The performance lens never asks for one | adversarial | |
| Durability or ordering as a speed-up (performance lens only) | A proposal to relax fsync, commit durability or the write-through ordering changes a correctness contract → architect; the performance lens may note the cost but does not file a fix | architect | performance |
| Kernel-versus-userspace mechanism | The chosen mechanism is the design's decision (`design.md` § "Choose kernel or userspace by evidence"); the lens does not re-argue it, only a cost above the design's stated path | adversarial if the design pins the path; else architect | performance |
| BPF verifier and XDP cost | `verifier-regress` and `xdp-perf` own the numbers after a run. Before a run the performance lens reasons about per-packet lookups and inline expansion; a bounds, endianness or helper-misuse bug is the bug hunter's | gates / performance | bug hunter |
| Style, naming, formatting | No lens. Compiler, clippy, `fmt` and `placement-lint` own it, except `domain-naming.md` violations (subtractive, `narration`) | none | |

**Out-of-diff findings**: every lens reads outside the diff — callers, callees, state owners, the pinned design (W1's repository-context phase). It files outside the diff only when the finding's trace starts from a changed line: the change newly makes the defect reachable, or newly breaks an unedited caller or callee (W1: "newly added"; `design.md` "No unrequested scope"). A pre-existing defect the change does not make reachable is recorded under `not_checked` with one line. The finding's `location` may be outside the diff; its `trace` names the changed line it starts from.

**Dropped-finding check**: the orchestrator verifies that every `checked_clean` and `not_checked` area of the lenses that ran (four, or five with performance), taken together, covers each changed file at least once. A changed file named by no lens is the dropped-finding signal.

---

## 8. Agent-definition outlines (quint-modeler house shape)

Common frontmatter: `name`, `description` (starts "Use during ... to ..."; names the dispatcher and what it returns), `tools`, `model`. Common body sections: `# <Name>`, one-paragraph purpose that names the governing rule, `## Inputs you are given`, `## What you do` (numbered), `## What you never do`, `## What you return (concise)`, then symptoms of a bad review.

Common to the project-local lenses (subtractive, bug hunter, security, and the proposed performance lens in 8.5). The adversarial lens has no project-local definition; see 8.1.
- **Model**: `sonnet`, stated in the frontmatter. Project memory records that `nw-*-reviewer` agents pin Haiku and inherit does not select the intended tier, and that every agent gets an explicit model. Evidence for a different tier is absent (Section 3.6), so no dissent to report. If the user later wants `opus` on the bug hunter or the security lens, that is a cost decision with no fetched support. [M]
- **Inputs**: a diff file path (not a shell; project memory: the reviewer agent has no shell, so the orchestrator writes the slice diff to a file), base and head SHAs, the design references (ADR, feature-delta section, roadmap step), and the lens's rule files.
- **Verbosity**: findings and `checked_clean` only; no summary paragraph that restates them.
- **Context step**: before the lens's own method, read the callers of each changed function (Grep for call sites), the functions and traits it calls, the owners of any state it reads or writes, and the pinned design; name them in `checked_clean`.
- **Never**: edit or write files, commit, push, create issues, spawn subagents, invent API or tests, file a pre-existing defect the change does not make reachable (a finding outside the diff is filed only when its trace starts from a changed line), issue a verdict.

### 8.1 Adversarial lens: `nw-software-crafter-reviewer`

The adversarial lens is the existing global agent `nw-software-crafter-reviewer`, dispatched with `model: sonnet`. There is no project-local definition.

- **Why no project-local agent**: the lens's Overdrive-specific checks — design fidelity (`CLAUDE.md` § "Implement to the design"), vertical slices (§ "Build vertical slices through production entry points"), `should_panic` RED scaffolds and the seven-item Quint conformance checklist (`testing.md`), ground the premise (`development.md`) — are carried by `CLAUDE.md` and `.claude/rules/*`, which every subagent receives. A project-local definition would restate them.
- **Dispatch**: the orchestrator passes the diff file path or commit range, the design references (ADR, feature-delta section, roadmap step with acceptance criteria), and `model: sonnet` (the agent's frontmatter pins Haiku). Its question is Section 5.1's: is this faithful to the pinned design and honestly tested? Its scope follows the shared read/file split: it reads callers, callees and the pinned design, and files a pre-existing divergence only when the change makes it reachable.
- **Output**: the agent's own verdict YAML with `defects[]` (`severity`, `location`, `description`, `suggestion`). The orchestrator ignores the verdict and routes each defect by the owner rule in `development.md` § "Every code review round runs five reviewers" (Section 6, "Adversarial lens output").

### 8.2 `subtractive-reviewer`

```markdown
---
name: subtractive-reviewer
description: Use after each DELIVER slice to find what the diff can remove or narrow without losing correctness. Dispatched by the orchestrator in parallel with the other three review lenses. Returns removal findings with the traced reason for each mechanism, never a verdict.
tools: Read, Grep, Glob
model: sonnet
---
```
- **Purpose**: apply `design.md` § "Correct, and no more than correct" and § "No unrequested scope" to the diff. Counter the ratchet that gap-hunting reviewers create.
- **Inputs**: diff file; the ADR and feature-delta for the slice; the review history file if one exists (to trace why a mechanism was added).
- **What you do**: for each added or touched mechanism answer questions (a)-(d) of Section 5.2 and record them; run items 1-11; rank by lines removable.
- **What you never do**: remove a mechanism whose reason you did not trace; propose a new abstraction; re-report compiler warnings; touch a validation, authorization, cleanup or atomic-claim path without `also_check`.
- **Returns**: findings with `fix_direction: remove | narrow`, the traced reason and the simplest correct alternative; `checked_clean` per file.
- **Symptoms of a bad review**: a "simplification" that adds a helper or trait; removal of a guard with no trace of why it exists; refactoring advice with no behavioural reason; style nits; empty review for a diff that adds a new knob or seam with no producer.

### 8.3 `bug-hunter`

```markdown
---
name: bug-hunter
description: Use after each DELIVER slice to find where the diff does the wrong thing, with a concrete trace per finding. Dispatched by the orchestrator in parallel with the other three review lenses. Returns traced findings and a checked-clean list, never a verdict.
tools: Read, Grep, Glob, Bash
model: sonnet
---
```
- **Purpose**: find defects the tests do not. Governing rules: `rust.md` (check-and-act, errors, concurrency), `reconcilers.md` symptoms, `development.md` (derived state, convergent record, aya patterns).
- **Tools note (proposal, user decides)**: `Bash` is requested only for a scoped confirming run through `cargo xtask lima run --` or `cargo xtask metal run --`; per project memory a reviewer normally has no shell, so without it the agent returns the proposed test in the finding and the orchestrator runs it. Adding `Bash` adds capability, so per `design.md` § "No unrequested scope" it is the user's call. Failure it prevents: `likely` findings that stay unconfirmed; cost: wall time per run plus the risk of leaked cgroup/XDP state (`testing.md` § "Leaked workload cgroups"); cheaper alternative: second re-trace.
- **Inputs**: diff file; the changed files; the design's stated postconditions.
- **What you do**: per function, write inputs and postcondition; run the four walks (interleaving, failure-path, cancellation, boundary-and-restart) plus the differential step; run items 1-13 of Section 5.3; mark `confirmed` only after a second independent re-trace or a failing test.
- **What you never do**: report a hypothesis as a finding; report design disagreement; fix; run bare `cargo nextest`; leave state behind after a run; file a pre-existing defect the change does not make reachable (an unedited caller the change breaks is filed, with the trace starting at the changed line).
- **Returns**: findings with complete `trace` (inputs or interleaving, `path:line` steps, wrong result); `hypotheses:` listed separately; `checked_clean` as walk-by-function entries naming the callers read.
- **Symptoms of a bad review**: "may race" with no interleaving; a trace that skips lines; a pre-existing defect the change does not make reachable, filed as a finding; a review that read only the changed lines (no caller or callee named in `checked_clean`); "consider adding a test" without a failing scenario; a clean report that names no function it walked; a bug that is a missing feature.

### 8.4 `security-reviewer`

```markdown
---
name: security-reviewer
description: Use after each DELIVER slice to find what an untrusted input or a failure can turn into, within the appliance threat model. Dispatched by the orchestrator in parallel with the other three review lenses. Returns findings that name the attacker, what they control and what they reach, never a verdict.
tools: Read, Grep, Glob
model: sonnet
---
```
- **Purpose**: apply the threat model in `CLAUDE.md` § "Overdrive runs on its own appliance OS": defend against workloads, network peers, operator-API callers and Overdrive's own failures; not foreign software on the node or root compromise.
- **Inputs**: diff file; the boundary table of Section 5.4; the `CLAUDE.md` identity sections; `vendors/cloud-hypervisor` docs when VMM-facing code changes (cite `path § section`); `vendors/linux` for kernel claims, cited `path:line @ v7.0` per `design.md` § "Ground every kernel claim".
- **What you do**: list boundaries the diff touches; run STRIDE per boundary; trace attacker-controlled inputs to the first sensitive operation; walk what each failure leaves for the next workload; run items 1-12 of Section 5.4.
- **What you never do**: report general-host hardening or root-compromise recovery; report rate limiting in the abstract; file a pre-existing defect the change does not make reachable (the path from boundary to sink is read through untouched code; a finding there is filed when the change newly exposes it); propose a new mechanism (propose per `design.md` § "No unrequested scope": failure, cost, cheaper alternative, to the orchestrator).
- **Returns**: findings with `attacker`, `trace`, `rule_cited` where a rule exists; `checked_clean` as boundary-by-boundary entries with the method used.
- **Symptoms of a bad review**: a finding that needs an attacker the appliance rules out; no `attacker` field; "validate input" with no tracing from boundary to sink; an exclusion list copied from a web-app prompt (dropping resource exhaustion by one workload); a kernel claim with no `vendors/linux` citation; flagging the operator CA being ephemeral as a defect (documented in `CLAUDE.md` § "Two distinct certificate authorities").

### 8.5 `performance-reviewer`

**Proposal status** (`design.md` § "No unrequested scope": failure, cost, cheaper alternatives):

- **Reachable failure it catches**: a delivered slice puts avoidable cost on a path that runs on every packet, connect, tick, deploy or stop, and no current lens owns it. Grounding in the repo: (a) the repo carries performance rules with no review owner: pre-sizing, borrow over clone, rkyv on hot reads, no blocking in async, zero steady-state disk reads, hot-path budgets and BPF instruction budgets (`rust.md`, `development.md`, `design.md`, `testing.md` Tier 4); (b) five benchmark families measure paths the product cares about (W27); (c) the repo's one documented large latency defect, #283 (12,020 ms healthy stop, of which a deliberate 2,002 ms wait and a 10,017 ms terminate to SIGKILL), was diagnosed by measurement after the fact, not by review. What I did not find: any record in the repo that a delivered slice shipped a performance defect a reviewer should have caught; git history and review artifacts were not searched for it. Without such a record the "failure it catches" is a plausible class, not a counted one. [M-L]
- **Cost**: one more agent per slice review round. Anthropic's measured figure is about 15x chat tokens for a multi-agent run on research tasks (W3, not review), so each added parallel agent adds roughly the cost of the others (inference; no review-specific cost data). Reading cost is lower than the bug hunter's because the lens only needs the changed functions' caller chains, but it needs the cardinality sources (catalogue, ADRs). Validation cost: none added (no new test lane, tool, or xtask command). A benchmark rerun is a separate user-approved cost: exclusive host admission, release build, at least 9 replicates per arm (W27).
- **Cheaper alternative A, fold into the subtractive lens**: add a "work on the hot path" checklist (items 3, 5, 8, 9 of Section 5.5) to `subtractive-reviewer`. For: removing redundant work is already its question; no new agent; same trace discipline (a/b/c/d). Against: its question is "can this be removed", not "is what remains costly"; a needed-but-slow scan or serial wait fits neither of its four questions, so the checklist would bolt a second question onto a lens defined by one. The repo's own argument for one lens per agent (`development.md`) applies, although that argument is itself an assertion, not a cited result (Section 3.6).
- **Cheaper alternative B, fold into the bug hunter**: add blocking-in-async, contention, quadratic-scan and unbounded-own-growth items (items 1, 2, 3, 7). For: it already walks error paths, cancellation and shared structures, and blocking and locks are in its checklist (item 2). Against: a performance finding needs a different evidence rule (cardinality plus counts, with measurement as the top rung) from the bug hunter's "trace to a wrong result", and mixing the two weakens the "a finding without a trace is a hypothesis" rule that makes the bug hunter precise. The `confirmed` threshold differs (a failing test vs a retained benchmark record).
- **Alternative C, do nothing and rely on gates**: `verifier-regress` and `xdp-perf` (BPF), the dst-lint `async fs` scan, clippy, and the benchmark families already catch their own classes mechanically. Against: none of them reads a diff for quadratic scans, serial waits, hydrate-time scans, per-event subprocess launches, or missing design budgets; benchmarks run after delivery on chosen families only.
- **Evidence on the lens itself**: none that an LLM reviewer finds performance defects reliably (Section 3.5). The related benchmarks report weak hot-spot localisation. Expect low precision for any finding without a count and a cardinality, which is why Section 5.5 makes those mandatory and caps unmeasured findings at `likely`.
- **Recommendation**: start with alternative A for one or two slice rounds (cheapest, reversible, adds no agent), record which performance observations the subtractive and bug-hunter lenses raised or missed, and compare them with what a later benchmark or the #283-style measurement finds. Add the fifth agent if misses recur. This is a recommendation on thin evidence; the user decides. If the user approves the fifth agent now, the outline below applies.

```markdown
---
name: performance-reviewer
description: Use after each DELIVER slice to find avoidable cost the diff puts on a path that matters, with a stated cardinality and a per-unit count for each finding. Dispatched by the orchestrator in parallel with the other review lenses. Returns findings with evidence class and measurement requests, never a verdict, and never runs a benchmark.
tools: Read, Grep, Glob
model: sonnet
---
```
- **Purpose**: apply the performance rules the repo already holds to the diff: `rust.md` (allocation, lifetimes, async), `development.md` § "Reconciler I/O" and § "aya-rs XDP / TC kernel-side patterns", `design.md` cost budgets, `testing.md` benchmark classification. Evidence over assertion: a finding is a complexity or count argument with a named cardinality, or a retained measurement.
- **Inputs**: diff file; the changed files; the design's stated hot-path budget if any; `benchmarks/catalogue.md` and `benchmarks/methodology.md`; `rust.md`, `development.md`, `testing.md`.
- **What you do**: classify each changed function's path from its production caller chain; skip cold one-shot paths; name cardinality and its source; count allocations, syscalls, fsyncs, locks, copies, lookups per unit; run items 1-14 of Section 5.5; for each finding set `evidence`, and when a catalogue family covers the path set `request_measurement`.
- **What you never do**: run a benchmark or any shell command; claim a latency or percentage without a retained record; ask for a timing assertion in a test; propose weakening durability or the fsync ordering; re-argue a mechanism the design chose; re-report gate outcomes; report cold-path or micro-optimisation findings; add a benchmark family or a test lane (propose it).
- **Returns**: findings per Section 6 with the `perf` block complete; `hypotheses:` separately; `checked_clean` as path-class entries ("per-evaluation: hydrate_actual in X reads through the port, no scan per target"); `not_checked` must list every path the diff touches whose cardinality source it could not find.
- **Symptoms of a bad review**: "may be slow" with no unit and no N; a finding on a cold path; a speed-up percentage with no record; flags every `Vec::new()` or `clone`; a finding that weakens an ordering or durability contract; a "use rkyv / arena everywhere" blanket recommendation; a finding that re-reports a `verifier-regress` number; the same finding as the bug hunter's under a different class; a clean report that names no path class.

### 8.6 Optional verifier (proposal; not part of the four)

- **Failure it prevents**: a `likely` blocker or high finding sent to a crafter on an unsound trace, costing a rework cycle (the repo already records such cycles in the `workflow-result-error-model` precedent).
- **Cost**: one extra agent per blocker/high finding, each starting cold (W2: fresh subagents gather context from scratch and can be slower); at about 15x chat cost per multi-agent run (W3).
- **Evidence**: self-reflection alone does not improve results (W6); a check against external evidence does (W11 abstract). No source tested majority voting or a second verifier on review comments (the closest, HalluJudge, is a snippet).
- **Cheaper alternative**: the orchestrator checks the schema mechanically (trace present, each `path:line` exists in the diff, `dedup_key` unique) without reading code; a lens reports `confirmed` only after its own second re-trace.
- Not recommended unless the user approves after seeing the false-positive rate from the first rounds.

---

## 9. Findings with confidence (index)

| Claim | Confidence | Reason |
|---|---|---|
| Narrow, diff-scoped, exclusion-listed prompt with a confidence floor is the published vendor security-review design | High | Prompt file read in full (W1); inconsistency in thresholds confirmed in the same file |
| A reviewer told to find problems always finds something; keep "skip style"; use read-only tools | Medium | One vendor doc, direct quote (W2) |
| LLMs mislabel correct code as defective; explanation-heavy prompts raise this; checking against tests mitigates | Medium | Two independent abstracts (W10, W11); mechanics not read |
| LLM vulnerability-detection claims are unreliable without grounding | Medium | Two primary abstracts (W5, W8); both on older models |
| Self-reflection without external feedback does not fix errors | Medium-High | ICLR 2024 paper (W6) on reasoning tasks; transfer to code review is inference |
| Review-agent quality metrics can hide poor signal-to-noise | Medium | CR-Bench abstract (W9); Cursor's metric is vendor-reported (W4) |
| Multi-agent cost about 15x chat; token use explains most variance | Medium | One vendor post (W3) on research tasks, not review |
| Single-lens beats multi-lens for review | Low | No controlled study found |
| Checked-clean lists reduce false positives | Low | No source; rationale only |
| Tokio cancel-safety list and the `.await`-only rule | High | Official docs (W12) plus repo `rust.md` |
| Firecracker and Cloud Hypervisor trust boundaries | High | Two primary project docs (W14, W16) |
| RustSec category list | High (list), Low (definitions) | Page lists ten names, no definitions (W13) |
| ANSSI LANG-ARITH / LANG-NOPANIC | Low | Search snippet only |
| Cilium audit: 22 issues, Envoy mutex finding | Low | Secondary summaries |
| Kubernetes kubelet PID/cgroup TOCTOU in the 2019 audit | Low | Search snippet citing a podcast and issue tracker |
| Anthropic `code-review` plugin: four parallel agents, 0-100 score, threshold 80 | Low-Medium | Marketplace and deepwiki summaries; command file not fetched; third-party variants disagree on agent count |
| SARIF fields `level`, `kind`, `baselineState` exist | Medium | Table of contents (W18); semantics from memory |
| Repo rules cited in Sections 5-8 | High | Read in this session |
| Reviewers read repository context beyond the diff and file only what the change newly introduces or breaks | Medium | Vendor design (W1: context-research phase, data-flow trace, "newly added by this PR") plus repo rules (`design.md` § "No unrequested scope"); no study compares diff-only with context-given reviewers (Section 10, item 22) |
| Hot spots are found by profiling; list of Rust profilers; DHAT for allocation hot spots | Medium-High | Rust Performance Book, two chapters (W19); no second independent source fetched |
| USE method: resource checklist; averages hide bursts; finds bottlenecks and errors only; "80% of issues with 5% effort" | Medium (method), Low (80/5 figure) | Author's primary page (W20); the figure is his own estimate, not a study |
| No more than 10 to 100 microseconds between `.await`; blocking stalls the runtime; `spawn_blocking` for blocking I/O | Medium-High | Tokio maintainer's article (W21), agrees with repo `rust.md` rule and its dst-lint gate; tokio docs not fetched |
| `with_capacity` saves reallocations; `clone` of heap values allocates | High | W19 and repo `rust.md` agree |
| Reconciler steady state pays zero disk reads; one fsync before dispatch | High (repo statement) | `development.md` read in context; not verified against code |
| redb `Durability::Immediate` vs `None` semantics | Medium | docs.rs page (W23) gives guarantees, not costs; cost statement is memory |
| Unbounded tokio channel never blocks send; bounded gives backpressure | High | docs.rs (W25); memory-growth inference unsourced |
| BPF verifier limit 1,000,000 instructions; verifier prunes states | Medium-High | `vendors/linux` `include/linux/bpf.h:2259` (grep; tag not re-checked) and kernel doc page (W26) |
| Firecracker boot and overhead targets and their measurement conditions | High | Primary spec (W24); cited only as an example of stating conditions |
| #283 stop-latency partition (0.119 ms, 2,002 ms, 10,017 ms) | Medium | Headings and result paragraph of the repo analysis read; body not read in full |
| Benchmark protocol (exclusive, 9 replicates, A/A, bootstrap) | High | `benchmarks/methodology.md` first 80 lines (W27); the remaining lines not read |
| LLMs improve code speed with test or simulator feedback (PIE: 6.86 vs 3.66 mean speedup) | Medium | Abstract only (W22); competitive C++, not review |
| Repository-level LLM agents are far from expert optimisation and weak at localising hot spots | Low | Search summaries of SWE-Perf and SWE-fficiency; the "localisation" attribution is the authors' per the summary, unverified |
| LLM reviewers find performance defects reliably | Not supported | No study found (Section 10) |
| A fifth performance reviewer is worth its cost | Low | No repo record of a missed performance defect found; no LLM-review evidence; plausible class only |
| Folding performance into the subtractive lens is the cheaper first step | Low-Medium | Argued from lens definitions; untested |

---

## 10. Knowledge gaps

1. **No controlled comparison of single-lens vs multi-lens LLM reviewers.** Searched: arXiv/web queries on LLM code review false positives and verifier agents. Found only indirect evidence. The repo's "drifts toward its strongest lens" is an assertion.
2. **No evidence on model tier for review precision.** Searched Anthropic posts and docs. Cost and token evidence only. The `sonnet` default rests on the repo directive.
3. **No study of checked-clean lists, required traces, or majority-vote verification on code review specifically.** Cursor Bugbot article did not mention parallel passes or voting. HalluJudge seen only as a search snippet.
4. **Anthropic's `code-review` plugin command file not retrieved** (404 at two URLs); its lens split, scoring and false-positive list are unverified beyond third-party summaries.
5. **Primary audit reports not read**: Cilium (Ada Logics), Kubernetes (Trail of Bits, Atredis), plus Firecracker and Cloud Hypervisor security audits if any exist. Finding-class mapping to Overdrive is therefore inference. The Cloud Hypervisor `docs/security.md` returned 404.
6. **ANSSI Rust guide rules** for `unsafe`, `Drop`/`forget`, FFI, and error handling not retrieved; only LANG-ARITH and LANG-NOPANIC seen via snippets. Rust unsafe-code-guidelines and the Rustonomicon not searched.
7. **redb semantics** (durability modes, single-writer behaviour, behaviour on dropped write transactions) not fetched; the bug-hunter checklist covers redb only through repo rules. The repo's memory notes cargo-mutants blindness to `spawn_blocking` bodies (project memory), which affects what the adversarial lens can assume about test strength; not independently verified here.
8. **aya/eBPF review guidance** beyond the repo's own rules not searched (verifier-specific pitfalls, map pinning races).
9. **Vendor engineering posts from Google (beyond AutoCommenter abstract), Meta, GitHub Copilot review, CodeRabbit, Graphite** not fetched. The nine-source brief asked for them; budget went to Anthropic, Cursor and papers.
10. **SARIF result-object semantics** not read (fetch stopped before section 3.27); mapping in Section 6 uses the table of contents plus memory.
11. **Kernel-claim grounding**: this document makes no kernel-behaviour claim of its own; the vsock/guest-reset statements are quoted from `CLAUDE.md`, which cites `vendors/linux`. They were not re-verified against the vendored source here.
12. **Own-pipeline false-positive rate unknown.** After the first review rounds, measuring findings per lens that the owner rejects would give the first local data; no such data exists today.

Performance-lens gaps:

13. **No study of an LLM reviewing a diff for performance defects.** Searched: arXiv and web queries on LLM performance-bug detection in code review, PerfCodeGen, SWE-Perf, SWE-fficiency, "Learning Performance-Improving Code Edits". Found optimisation benchmarks (generation with test or simulator feedback), not review. False-positive rate for performance comments is unknown. The only blog benchmark found (54 pull requests) is anecdotal and was not used.
14. **No repo record of a delivered performance defect that review missed.** Not searched: `git log`, `docs/evolution/*`, and review artifacts for performance regressions found after delivery. The #283 analysis was read only in outline. Whether the fifth lens catches a counted failure is unknown; Section 8.5's recommendation rests on this.
15. **Kernel claims.** The 1,000,000-instruction constant was found by grep in `vendors/linux/include/linux/bpf.h`; the checked-out tag was not verified as `v7.0` here. Cost claims about `HASH_OF_MAPS` (two lookups), `cgroup/connect4` dispatch and vsock overhead are repo statements or memory, not read in the kernel source; `design.md` requires `path:line @ v7.0` before a design relies on them.
16. **redb cost model not sourced.** The docs.rs page states guarantees only; fsync cost per commit, group commit behaviour and single-writer contention were not fetched. A per-request-transaction finding therefore rests on memory for its magnitude.
17. **Google, Meta and other performance-review practices not fetched.** The brief asked for them; budget went to primary tooling docs. Google's "Software Engineering at Google" performance chapters and Meta's published performance-regression tooling would add practitioner evidence for severity by reach times magnitude, which here is my synthesis. Not cited.
18. **Cloud Hypervisor boot-time and overhead documentation, Cilium BPF performance guidance not retrieved.** The Firecracker spec was fetched; the Cloud Hypervisor docs were not searched, and the Cilium tuning page contained no benchmarking methodology. Any Cloud Hypervisor boot or memory figure is therefore absent from this document.
19. **Rust Performance Book chapters on type sizes, hashing, and build configuration, and the Benchmarking chapter, not read.** Only "Profiling" and "Heap Allocations" were read.
20. **Overdrive's own ADRs for benchmark statistics (ADR-0300 to ADR-0305) and the BPF verifier-complexity research note not read.** `benchmarks/methodology.md` summarises them; claims about the statistics rest on that summary.
21. **No evidence on whether a reviewer with benchmark access outperforms one without.** Section 5.5's recommendation of no benchmark tool access is a cost argument from repo rules, not a measured result.

Scope gap:

22. **No study found comparing reviewers given only the diff with reviewers given repository context** (callers, callees, state owners, the pinned design). Searched alongside the queries in items 1 and 3. The read-broadly, file-narrowly split in Sections 1, 5 and 7 rests on vendor design (W1's repository-context phase and its "newly added by this PR" limit) and on the repo rules (`design.md` § "No unrequested scope"), not on a measured comparison. Confidence Medium.

---

## 11. Recommendations for further work

1. Fetch the Cilium and Kubernetes primary reports and extract finding classes, to turn Section 3.4 audit mentions from Low to Medium.
2. Run the four lenses on two past slices with known defects (e.g. the `workflow-result-error-model` invented-surface precedent in `CLAUDE.md`) and record which lens catches which; this is the only available test of Section 7's ownership table.
3. After round one, review rejected findings per lens; tighten the exclusion lists before considering a verifier agent.
4. For the performance lens: search `git log` and `docs/evolution/` for slices where a performance defect was found after delivery (the #283 stop latency is one), and check which of the five lenses, if any, would have flagged it from the diff alone. That is the test of whether the fifth agent catches a counted failure. Start with the subtractive-lens checklist (Section 8.5, alternative A) and compare.
5. Read the Rust Performance Book's Benchmarking and type-size chapters, the redb design documentation for commit cost, and Cloud Hypervisor boot documentation, to lift the Low and memory-sourced claims in Section 3.5.

## Full citations

[W1] Anthropic. `claude-code-security-review`, `claudecode/prompts.py`. github.com/anthropics/claude-code-security-review. Accessed 2026-12-08.
[W2] Anthropic. "Best practices for Claude Code". https://code.claude.com/docs/en/best-practices. Accessed 2026-12-08.
[W3] Anthropic Engineering. "How we built our multi-agent research system". https://www.anthropic.com/engineering/multi-agent-research-system. Accessed 2026-12-08.
[W4] Cursor. "Bugbot learning". https://cursor.com/blog/bugbot-learning. Accessed 2026-12-08.
[W5] Ding et al. "Vulnerability Detection with Code Language Models: How Far Are We?" arXiv:2403.18624. Accessed 2026-12-08.
[W6] Huang et al. "Large Language Models Cannot Self-Correct Reasoning Yet". arXiv:2310.01798 (ICLR 2024). Accessed 2026-12-08.
[W7] Vijayvergiya et al. "AI-Assisted Assessment of Coding Practices in Modern Code Review". arXiv:2405.13565. Accessed 2026-12-08.
[W8] Ullah et al. "LLMs Cannot Reliably Identify and Reason About Security Vulnerabilities (Yet?)". arXiv:2312.12575 (IEEE S&P 2024). Accessed 2026-12-08.
[W9] CR-Bench / CR-Evaluator. arXiv:2603.11078. Accessed 2026-12-08.
[W10] "Uncovering Systematic Failures of LLMs in Verifying Code Against Natural Language Specifications". arXiv:2508.12358. Accessed 2026-12-08.
[W11] "Are LLMs Reliable Code Reviewers?" arXiv:2603.00539. Accessed 2026-12-08.
[W12] Tokio. `select!` macro documentation, "Cancellation safety". https://docs.rs/tokio/latest/tokio/macro.select.html. Accessed 2026-12-08.
[W13] RustSec. Advisory categories. https://rustsec.org/categories/. Accessed 2026-12-08.
[W14] Firecracker. `docs/design.md`. https://github.com/firecracker-microvm/firecracker/blob/main/docs/design.md. Accessed 2026-12-08.
[W15] Cloud Hypervisor. `SECURITY.md`. https://github.com/cloud-hypervisor/cloud-hypervisor/blob/main/SECURITY.md. Accessed 2026-12-08.
[W16] Cloud Hypervisor. `docs/threat-model.md`. https://raw.githubusercontent.com/cloud-hypervisor/cloud-hypervisor/main/docs/threat-model.md. Accessed 2026-12-08.
[W17] Microsoft Learn. "Threats - Microsoft Threat Modeling Tool" (STRIDE). https://learn.microsoft.com/en-us/azure/security/develop/threat-modeling-tool-threats. Accessed 2026-12-08.
[W18] OASIS. SARIF v2.1.0. https://docs.oasis-open.org/sarif/sarif/v2.1.0/sarif-v2.1.0.html (table of contents only). Accessed 2026-12-08.
[W19] Nethercote, N. "The Rust Performance Book", chapters "Profiling" and "Heap Allocations". https://nnethercote.github.io/perf-book/profiling.html and https://nnethercote.github.io/perf-book/heap-allocations.html. Accessed 2026-12-08.
[W20] Gregg, B. "The USE Method". https://www.brendangregg.com/usemethod.html. Accessed 2026-12-08.
[W21] Ryhl, A. "Async: What is blocking?". https://ryhl.io/blog/async-what-is-blocking/. Accessed 2026-12-08.
[W22] Shypula et al. "Learning Performance-Improving Code Edits". arXiv:2302.07867 (abstract). Accessed 2026-12-08.
[W23] redb. `Durability` enum. https://docs.rs/redb/latest/redb/enum.Durability.html. Accessed 2026-12-08.
[W24] Firecracker. `SPECIFICATION.md`. https://github.com/firecracker-microvm/firecracker/blob/main/SPECIFICATION.md. Accessed 2026-12-08.
[W25] Tokio. `sync::mpsc` module documentation. https://docs.rs/tokio/latest/tokio/sync/mpsc/index.html. Accessed 2026-12-08.
[W26] Linux kernel documentation. "eBPF verifier". https://docs.kernel.org/bpf/verifier.html. Accessed 2026-12-08.
[W27] Overdrive. `benchmarks/methodology.md` and `benchmarks/catalogue.md` (repository files). Read 2026-12-08.
Repo, performance lens: `docs/analysis/root-cause-analysis-vm-lifecycle-latency-283.md` (headings and result paragraph); `vendors/linux/include/linux/bpf.h:2259` (grep).
Search-only (performance lens): arXiv:2412.03578 PerfCodeGen (Peng et al.); arXiv:2507.12415 SWE-Perf; arXiv:2511.06090 SWE-fficiency; arXiv:2601.18844 (false-positive reduction in static bug detection, hybrid with LLMs); CR-Bench arXiv:2603.11078 (W9) as returned for the performance query.
Search-only: CNCF blog, "A well-secured project: Cilium security audits 2022 published" (cncf.io, 2023-02-13); OSTIF, "Results of the Cilium Security Engagement"; Kubernetes blog, "Current state: 2019 third party audit of Kubernetes" (2022-10-05); ANSSI, "Programming Rules to Develop Secure Applications With Rust" v1.0 (2020-06); HalluJudge arXiv:2601.19072; Anthropic `code-review` plugin summaries (claude.com/plugins/code-review, deepwiki.com/anthropics/claude-plugins-official).

## Research metadata

Examined: 55+ pages and files | Cited: 27 fetched web sources (W1-W27), 11 search-only, 17 repo files | Tool failures: 9 fetches (404 or redirect) listed in Section 2, plus 4 performance-lens fetches that returned nothing usable (Section 2) | Output: `docs/research/review/dedicated-review-agents-comprehensive-research.md`
