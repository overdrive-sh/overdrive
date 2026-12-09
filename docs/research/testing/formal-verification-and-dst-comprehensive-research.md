# Research: Formal verification and deterministic simulation testing — overlap, integration, best practices (with seed strategy)

**Date**: 2026-12-01 | **Researcher**: nw-researcher (Nova) | **Confidence**: (pending) | **Sources**: (pending)

## Executive Summary
Formal methods and deterministic simulation testing (DST) are complements, not substitutes. Model checking (TLA+/TLC/Apalache/Quint, P) gives exhaustive-to-a-bound design assurance on an abstraction; DST runs the real implementation under a seeded, fault-injecting scheduler. The evidence (Antithesis' Raft study, CCF, MongoDB, Cirstea et al.) shows the bugs that escape are in what the model omits, in unstated assumptions, and in spec-implementation drift, which is exactly where trace validation, trace replay (quint-connect/Modelator) and simulation overlap.

Mature DST systems share one design: a single root seed fans out into scheduling, fault timing and fault selection, so a seed plus a commit reproduces a whole trajectory (FoundationDB, TigerBeetle, S2, RisingWave, MadSim). Volume is large and mostly outside the PR path: FDB tens of thousands of nightly simulations, TigerBeetle a continuous ~1,000-core fleet, S2 thousands of nightly trials, RisingWave 16 parallel seeds per CI test with an unbounded nightly. Swarm testing (Groce et al.: +42% distinct crashes) is the established way to avoid uniform fault mixes; TigerBeetle applies it to data-structure fuzzers, and FDB's BUGGIFY enables fault sites per run.

Against this, Overdrive's harness runs one OS-entropy seed per invocation, CI is manual-only, nightly has no DST job, turmoil is unused, and most invariants barely use the seed. Quint conformance and DST should divide work by abstraction level (spec-to-owner drift vs composed-system faults); importing spec invariants as DST oracles and validating DST traces against specs are possible but are new scope for the user to decide. Confidence overall: Medium (several primary sources unreachable; see Knowledge Gaps).

## Research Methodology
**Search Strategy**: targeted web searches per sub-question, then page fetches of first-party docs/papers; local repo reads (rules, harness, ADR-0006, CI workflows, quint driver). **Source Selection**: academic (arxiv/usenix/acm) and first-party engineering docs for each system, vendor material marked as such. **Verification**: 2-3 sources per major claim where possible; first-party-only claims flagged Medium. Interpretation is labelled. Search-tool summaries were used where fetches failed and are marked.

## Findings

### Part 1 — Formal verification side

**F1.1 Trace validation links a spec to an implementation without proving the implementation.**
Evidence: CCF "smart casual verification" writes TLA+ specs of the consensus protocol and client consistency model, then "validate[s] traces from the CCF implementation against those specs"; it reports six bugs caught and integration into CI (Howard, Kuppe, Ashton, Chamayou, Crooks, NSDI'25). Traces come from existing CCF tests, not live production.
Sources: [USENIX NSDI'25](https://www.usenix.org/conference/nsdi25/presentation/howard); [arXiv 2406.17455](https://arxiv.org/abs/2406.17455v2). Secondary: [Decentralized Thoughts](https://decentralizedthoughts.github.io/2025-05-23-smart-casual-verification) (spec/trace atomicity-grain mismatch had to be worked around).
Confidence: High (2 primary). Analysis: the pattern is "spec + existing tests + trace check in CI", i.e. the tests supply the schedules and the spec supplies the oracle.

**F1.2 TLA+ trace validation found discrepancies in every program tried.**
Evidence: Cirstea, Kuppe, Loillier, Merz reduce trace validation to constrained model checking in TLC; applied to several distributed programs they "found discrepancies between specifications and implementations in every case" (abstract, paraphrased by search tool; verify wording against paper).
Source: [arXiv 2404.16075](https://arxiv.org/abs/2404.16075v2) (SEFM 2024).
Confidence: Medium (1 primary; second is CCF paper F1.1, same research group, so not independent).

**F1.3 MongoDB's experience: trace-checking vs test-case generation.**
Evidence: "eXtreme Modelling in Practice" (VLDB 2020) tried model-based trace-checking (MBTC) on the Server replication protocol and model-based test-case generation (MBTCG) on Realm Sync OT. MBTC was judged "impractical" for the highly abstract server spec; MBTCG was "highly successful" with 100% branch coverage of the specified algorithm.
Sources: [arXiv 2006.00915](https://arxiv.org/abs/2006.00915v1); [MongoDB engineering blog](https://mongodb.com/blog/post/engineering/conformance-checking-at-mongodb-testing-our-code-matches-our-tla-specs); [Davis blog](https://emptysqua.re/blog/extreme-modelling-in-practice/) (medium trust, same author).
Confidence: Medium-High. Analysis: spec abstraction level determines whether conformance is practical; a spec abstract enough to model-check cheaply may be too far from the code to replay.

**F1.4 AWS: P, PObserve, DST and PBT are used together.**
Evidence: Brooker & Desai, "Systems Correctness Practices at AWS" (ACM Queue/CACM 2025): P is a state-machine language "developed at AWS since 2019"; used by S3, DynamoDB, Aurora; PObserve takes structured logs from running systems and validates post hoc that they match behaviours allowed by the P spec; DST is "a distributed system executed on a single-threaded simulator with control over all sources of randomness"; property-based testing (ShardStore) and fault injection (FIS) are also used. The 2015 CACM piece reported formal methods "find bugs in system designs that cannot be found through any other technique we know of."
Sources: [CACM](https://cacm.acm.org/practice/systems-correctness-practices-at-amazon-web-services) and [ACM Queue](https://queue.acm.org/detail.cfm?id=3712057) (page text only via search snippets; direct fetch returned 403); [CACM 2015](https://cacm.acm.org/magazines/2015/4/184701-how-amazon-web-services-uses-formal-methods/fulltext); [AWS Aurora DSQL paper](https://arxiv.org/pdf/2607.13276) (notes DST follows FoundationDB).
Confidence: Medium (snippets only). S3-strong-consistency P details: see Knowledge Gaps.

**F1.5 Quint / quint-connect: trace replay against Rust.**
Evidence: Quint generates traces; quint-connect replays them against the Rust implementation. `#[quint_test]` runs a named run; `#[quint_run]` runs many traces in simulation mode; `Driver::step` maps actions via `switch!`; `State::from_driver` projects implementation state, compared to spec state after each step; failed runs print a seed, `QUINT_SEED` reproduces; anonymous actions in `step` are unsupported.
Source: [quint-connect README](https://github.com/quint-co/quint-connect). Confidence: Medium (1 first-party source).

**F1.6 Model-guided fuzzing: a spec can define coverage for implementation testing.**
Evidence: ModelFuzz (Gulcan, Kulahcioglu Ozkan, Majumdar, Nagendra) uses a TLA+ model to define coverage for random test generation; beats random, scheduler-coverage-guided and mutation-guided exploration on Etcd-raft, RedisRaft and others; 13 unknown bugs, 4 only found by model-guided fuzzing.
Source: [arXiv 2410.02307](https://arxiv.org/abs/2410.02307). Confidence: Medium (1 primary).

### Part 2 — DST side

**D2.1 FoundationDB: whole cluster in one single-threaded deterministic process, at massive volume.**
Evidence: "deterministic simulation of an entire FoundationDB cluster within a single-threaded process"; simulation models machines, disk speed, disk full, network delivery; "tens of thousands of simulations every night"; "roughly one trillion CPU-hours" total; faults include machine shutdown/reboot, datacenter failure, degraded performance, delayed channels, and swizzle-clogging (clog a random node subset one by one, unclog in random order). Simulated time runs ~10x slower than real time.
Source: [FDB docs: Simulation and Testing](https://apple.github.io/foundationdb/testing.html). Corroboration: [Strange Loop 2014 talk page](https://thestrangeloop.com/2014/testing-distributed-systems-w-slash-deterministic-simulation.html); [slides](https://www.slideshare.net/slideshow/deterministic-simulation-testing/39333008); [FDB book](https://pierrez.github.io/fdb-book/meet_fdb/correctess.html).
Confidence: High for volume and design (first-party docs); Medium for BUGGIFY details.

**D2.2 BUGGIFY: in-code fault points active only in simulation.**
Evidence: per secondary notes, BUGGIFY "only ever evaluates to true when run in simulation" and enabled sites fire with 25% probability by default; Wilson's slides show it shrinking send sizes and disabling timeouts so "disasters" happen more often than reality. The FDB testing page itself does not mention BUGGIFY.
Sources: [Strange Loop slides](https://www.slideshare.net/slideshow/deterministic-simulation-testing/39333008); [nmbr7 notes](https://nmbr7.github.io/notes/distributed/deterministic-simulation-testing/) (low-medium). The "enabled sites" wording implies per-run random enabling of each site, i.e. a swarm-like mechanism; this is my inference, flagged as interpretation.
Confidence: Medium. Gap: SIGMOD'21 text not read directly.

**D2.3 TigerBeetle VOPR: seed derives the fault configuration; fleet runs continuously; liveness mode.**
Evidence: seed + git commit replays a failure exactly; the seed also tunes fault parameters (packet drop/reorder, partitions, disk read/write corruption); a 2025 newsletter reports a continuous fuzzing fleet (CFO) on 1,000 CPU cores that pushes failed seeds to the DevHub, and that only 1-10% of CFO time goes to VOPR. The 2023 liveness post: safety mode injects faults "uniformly" by rolling a die each tick; liveness mode switches after a period of fault injection, picks a quorum "core", restarts it, heals partitions between core replicas, makes non-core failures permanent, and fails if a core replica still misses log entries after a timeout. The post lists swarm testing only as inspiration.
Sources: [TigerBeetle docs (VOPR)](https://docs.tigerbeetle.com/about/vopr) (redirect; content via search summary); [HACKING.md](https://github.com/tigerbeetle/tigerbeetle/blob/main/docs/HACKING.md) (fetch 503, search summary only); [Liveness post](https://tigerbeetle.com/blog/2023-07-06-simulation-testing-for-liveness/); [Feb 2025 newsletter](https://tigerbeetle.com/newsletters/2025-03-05-february-in-tigerland); [Jepsen TigerBeetle 0.16.11](https://jepsen.io/analyses/tigerbeetle-0.16.11).
Confidence: Medium-High.

**D2.4 Antithesis: deterministic hypervisor + feedback-guided exploration + timelines.**
Evidence: containerised software runs in a deterministic hypervisor with continuous fault injection; each notable event can start a new timeline; on interesting behaviour it snapshots state and explores many futures ("multiverse"); detection by assertions (a form of property-based testing); faults are injected throughout, interleaved with the workload, and can be paused so `eventually` commands test recovery.
Sources: [How Antithesis works](https://antithesis.com/docs/introduction/how_antithesis_works/); [Fault injection docs](https://antithesis.com/docs/concepts/fault_injection/); [product page](https://antithesis.com/product/) (vendor). Confidence: Medium-High (vendor-first-party for own system).

### Part 3 — Overlap and integration (first cut; see below for synthesis)

**O3.1 Antithesis on Raft: verified/specified protocols still have implementation bugs.**
Evidence: bugs found in "every Raft implementation" tested (HashiCorp Raft, Aeron Cluster, OpenRaft, MicroRaft). HashiCorp: async heartbeats (safety), deadlock after leadership transfer (liveness), snapshot-install livelock (liveness). One hour of testing produced violations; partitions and "turbulence" alone sufficed for the safety bug; liveness bugs were caught by `eventually` checks after faults stop. The authors note the Raft TLA+ spec "covers the core protocol" but excludes InstallSnapshot, and leadership transfer "was never formally verified"; "you're verifying the model and not the implementation itself"; unstated assumptions (synchronous nodes, atomic persistence of currentTerm/votedFor) are where implementation errors cluster. (The task framing said "TLA+ specs were verified"; the post's actual claim is narrower: the specs exist and cover the core, not the buggy features.)
Source: [Antithesis blog 2026](https://antithesis.com/blog/2026/finding-bugs-in-raft-implementations/) (vendor; single source). Corroborating context: etcd robustness testing with Antithesis [etcd.io](https://etcd.io/blog/2025/autonomus_testing_with_antithesis/) [CNCF](https://www.cncf.io/blog/2025/09/25/autonomous-testing-of-etcds-robustness/) (not read in detail).
Confidence: Medium (one detailed source, vendor interest).


### Part 3 — Overlap and integration
(pending)

**O3.2 What each approach catches that the other cannot (synthesis, mostly interpretation backed by F1.x/D2.x/O3.1).**
| Bug class | Model checking (TLC/Apalache/Quint verify) | DST / simulation | Conformance (trace replay / trace validation) |
|---|---|---|---|
| Protocol/design flaw at modelled granularity | Exhaustive to a bound; the only technique that proves absence within it (AWS 2015: finds design bugs "that cannot be found through any other technique we know of") | Only if a seed happens to reach it | n/a |
| Implementation bug in code the model omits (Antithesis: InstallSnapshot, leadership transfer, async heartbeat thread) | Blind: model never contained it | Finds it, if the sim exposes the interleaving | Only for the modelled actions |
| Unstated assumption (atomic persistence of term/vote, synchronous nodes) | Assumed, not checked | Violated by crash/partition faults | Surfaces as divergence |
| Spec-vs-impl drift | Blind | Blind (unless an oracle encodes the spec) | The purpose of this layer (CCF; Cirstea et al.: discrepancies in every program tried) |
| Liveness after faults | Checkable on model | Needs a heal-then-check phase (TigerBeetle "core" liveness mode; Antithesis `eventually`) | Not covered |
| Bytes-to-message / framing / OS-level bugs | Blind | Blind if sim is message-level (Fowler: simulator "never runs the code that turns bytes into messages") | Blind |
Sources: [Antithesis Raft post](https://antithesis.com/blog/2026/finding-bugs-in-raft-implementations/); [Fowler DST article](https://martinfowler.com/articles/deterministic-simulation-testing.html); [CACM 2015](https://cacm.acm.org/magazines/2015/4/184701-how-amazon-web-services-uses-formal-methods/fulltext); [TigerBeetle liveness post](https://tigerbeetle.com/blog/2023-07-06-simulation-testing-for-liveness/); F1.1, F1.2.
Confidence: Medium (the table is a synthesis; each cell has at least one source, not three).

**O3.3 Integration patterns found in the literature.**
1. *Spec traces replayed against implementation* (Modelator/quint-connect, MongoDB MBTCG): spec generates inputs; implementation state is compared after each step. MongoDB found this effective where the spec was concrete enough (Realm Sync), impractical where abstract (Server). Sources: F1.3, F1.5; [Quint docs summary](https://quint.sh/docs/what-does-quint-do) (a simulator "only checks a certain number of samples and doesn't provide a guarantee"; model checkers explore all states) and [a quint-connect blog walk-through](https://see-quick.github.io/posts/model-based-testing-with-formal-verification) (medium trust; MBT "explores some paths, not all, so it does not prove correctness").
2. *Implementation traces validated against spec* (CCF, Cirstea et al., AWS PObserve): the direction opposite to (1). CCF takes traces from existing tests; PObserve takes production logs. Sources: F1.1, F1.2, F1.4.
3. *Spec defines coverage for fuzzing* (ModelFuzz): model state coverage guides which schedules/faults to keep. Source: F1.6.
4. *Spec invariants as simulation oracles*: AWS describes P specs, DST and PBT as complementary layers, but I found no source that states "the P invariant is executed inside the DST run" in so many words. TigerBeetle's protocol-aware simulator does check hand-written per-replica invariants (commit-checksum agreement, manifest agreement, byte-identical replicas) from inside the simulator, which is the same idea implemented as code rather than imported from a spec ([TigerBeetle protocol-aware DST](https://tigerbeetle.com/blog/2026-08-20-protocol-aware-dst)). Confidence: Medium-Low for "spec-derived oracle in sim" as an established pattern; High for "simulator-internal invariants" as established.
5. *Black-box contrast*: Jepsen "construct[s] random operations... and construct[s] a concurrent history" on real binaries; TigerBeetle argues protocol-aware DST reaches invariants not visible at the API boundary. Jepsen's TigerBeetle report (funded by TigerBeetle) found crashes and upgrade panics but not consensus violations; DST and Jepsen target different layers. Sources: [Jepsen TigerBeetle 0.16.11](https://jepsen.io/analyses/tigerbeetle-0.16.11); [TigerBeetle protocol-aware DST](https://tigerbeetle.com/blog/2026-08-20-protocol-aware-dst). Confidence: Medium.

**O3.4 DST pitfalls from Rust practitioners.** S2: nondeterminism leaked from timestamps in HTTP packets, dependencies' threads/RNG/clock reads, and Rust `HashMap` randomisation; Turmoil alone did not control time/randomness in dependencies, so they built `mad-turmoil` (libc overrides); a CI "meta test" reruns the same seed and compares TRACE logs ("down to the last bytes on the wire"). MadSim offers `MADSIM_TEST_CHECK_DETERMINISM`. Fowler: determinism "cannot be added as an afterthought" and one violation "will silently break the replayability guarantee". Sources: [S2 DST post](https://s2.dev/blog/dst); [Fowler](https://martinfowler.com/articles/deterministic-simulation-testing.html); [docs.rs madsim](https://docs.rs/crate/madsim/latest) (env var name came via search summary only). Confidence: High for the S2/Fowler agreement.

### Part 4 — Seed strategy best practice

**S4.1 Budgets observed in practice (what was reported, not a prescription).**
| Project | Per-change budget | Nightly / continuous | Source |
|---|---|---|---|
| FoundationDB | not reported | "tens of thousands of simulations every night"; ~1 trillion CPU-hours total | [FDB docs](https://apple.github.io/foundationdb/testing.html) |
| TigerBeetle | not reported | CFO on ~1,000 cores, continuous; failed seeds pushed to DevHub; fair scheduler added because long LSM fuzzers starved short VOPR runs (VOPR had 1-10% of CFO time before fix); CPU utilisation 25% -> 80% | [TB newsletter Feb 2025](https://tigerbeetle.com/newsletters/2025-03-05-february-in-tigerland) |
| S2 | DST "on every PR, commit" (count not given) | "thousands of nightly trials" | [S2](https://s2.dev/blog/dst) |
| RisingWave | each deterministic test run with different seeds, 16 in parallel (one per CI core); PR target under 20 min | daily on main, no time limit; an older CI snapshot shows `MADSIM_TEST_NUM=10` for one job (stale) | [RisingWave part 2](https://www.risingwave.com/blog/applying-deterministic-simulation-the-risingwave-story-part-2-of-2); [main-cron.yml snapshot](https://www.github.com/risingwavelabs/risingwave/blob/3e9107beeaa07aad4213c99382c95ce08e233cba/ci/workflows/main-cron.yml) |
| Antithesis (vendor) | "just one hour of testing" found Raft violations | continuous exploration over timelines | [Antithesis Raft post](https://antithesis.com/blog/2026/finding-bugs-in-raft-implementations/) |
Pattern (interpretation): per-change = small fixed number of fresh seeds sized to CI cores/time; nightly = open-ended, time-budgeted; continuous fleet scheduling needs fairness across fuzzer types. No source gave a principled formula for N; the numbers are engineering judgment. Confidence: Medium (4 independent projects agree on the shape; magnitudes vary 10^1 to 10^4+).

**S4.2 Swarm testing: randomise which features are on, per run.**
Evidence: Groce et al. (ISSTA'12): instead of every test using every feature, generate many random configurations each omitting some features, give each equal time; a week of swarm testing found 42% more distinct crashes in C compilers than a hand-tuned default configuration; features can block interesting behaviour or compete for space within a test. TigerBeetle's data-structure fuzzers apply it: seed picks k of n operations (k uniform in 1..n), assigns weights 1..100 to the chosen, 0 to the rest; motivating example: equal push/pop weights keep a queue short so large queues never get exercised. The TigerBeetle liveness post lists swarm testing as an inspiration, and a third-party note says VOPR prints a seed-derived option set (replica/client counts, partition probabilities). FDB BUGGIFY sites are enabled per run (secondary source), a swarm-like effect.
Sources: [Groce et al. ISSTA'12](https://www.cefns.nau.edu/~adg326/issta12.pdf) (PDF fetch failed TLS; claims via [NAU record](https://experts.nau.edu/en/publications/swarm-testing/) and [Reid's related-work note](https://alastairreid.github.io/RelatedWork/papers/groce:issta:2012)); [TigerBeetle swarm post](https://tigerbeetle.com/blog/2025-04-23-swarm-testing-data-structures/); [TB liveness post](https://tigerbeetle.com/blog/2023-07-06-simulation-testing-for-liveness/); [TB docs](https://docs.tigerbeetle.com/about/vopr).
Confidence: High for the technique; Medium for "VOPR cluster-level swarm" (not stated first-party in what I could read; TB's protocol-aware post does not mention it).

**S4.3 A seed only has value if it drives the schedule and the faults.**
Evidence: S2: "each choice flows from a single point – the random number generator (RNG) seed", including Tokio's scheduler RNG (select! branch choice), Turmoil's network, and `getrandom` overrides. Fowler: the PRNG decides each tick which fault (isolation, pair partition, delayed/dropped link) to inject and "the same seed produces the same sequence of faults". TigerBeetle: seed plus git commit replays the exact simulation; the seed also derives the fault parameters. FDB: determinism makes runs exactly repeatable. Corollary (interpretation): a seed that only parameterises IDs or feeds an RNG nobody draws from reproduces nothing and explores nothing; a test of that is a "determinism meta test" (S2) plus a "does a different seed change the trace?" check (my suggestion, no source).
Sources: [S2](https://s2.dev/blog/dst); [Fowler](https://martinfowler.com/articles/deterministic-simulation-testing.html); [TB docs](https://docs.tigerbeetle.com/about/vopr); [FDB docs](https://apple.github.io/foundationdb/testing.html). Confidence: High.

**S4.4 Fault breadth reported.** FDB: machine shutdown/reboot, network/machine/datacenter failure, disk full, degraded performance, delayed channels, swizzle-clogging. TigerBeetle: crash/restart replicas, packet drop/reorder, asymmetric healing partitions, read/write disk corruption, plus a post-fault liveness phase. RisingWave: periodic random node kills with restart, throttled by trigger probability, deliberately not injected during non-idempotent data modification. Antithesis: network latency/drop/partition/clog, node faults, overlapping, pausable for `eventually` checks. Clock skew is reported by S2/mad-turmoil (time override) rather than as a headline fault elsewhere. Sources: FDB docs; TB liveness post; RisingWave part 2; Antithesis fault docs; S2. Confidence: High.

**S4.5 Failing seed -> regression.** Sources agree a seed reproduces a failure (TigerBeetle: "seed and Git commit hash"; RisingWave: same seed, "identical results"; S2: a CI seed reproduced on a Mac). I found no first-party source describing a committed corpus of historically failing seeds; Fowler does not recommend one; one secondary Rust framework docs discuss pinning a seed with one iteration. Interpretation: because reproduction needs the same commit (TB), a pinned seed rots as code or generator changes; a pinned seed is a weak regression test, whereas pinning the *schedule/fault script* the seed generated (an explicit list) survives generator changes. Overdrive's `volume_launch` already prints the schedule in the failure message. Confidence: Low-Medium (absence of evidence; flagged in Knowledge Gaps).
Sources: [TB docs](https://docs.tigerbeetle.com/about/vopr); [RisingWave part 2](https://www.risingwave.com/blog/applying-deterministic-simulation-the-risingwave-story-part-2-of-2); [S2](https://s2.dev/blog/dst); [moonpool book on seeds](https://pierrez.github.io/moonpool/part2-foundations/03-seeds.html) (low trust).

**S4.6 Coverage-guided seed selection.** Antithesis uses feedback-guided exploration with snapshot/branching of "interesting" states; ModelFuzz uses model coverage. Bandit-style seed scheduling exists in fuzzing generally (T-Scheduler, [arXiv 2312.04749](https://arxiv.org/pdf/2312.04749), not read beyond title). I found no Rust DST project that reports coverage-guided seed selection; the open-source norm is uniformly random seeds. Confidence: Medium.

### Part 5 — Grounding against Overdrive

Spot-checks of the pre-established audit (all confirmed unless noted):
- One seed per `cargo dst` invocation, from OS entropy: `crates/overdrive-sim/src/bin/dst.rs:84` (`seed.unwrap_or_else(fresh_seed)`), `:149-150` (`rand::random()`), single run at `:91-95` (`Harness::new()` ... `.run(effective_seed)`). `--seed`/`--only` are the only flags (`:45-49`).
- CI runs it once: `.github/workflows/ci.yml:578-583` (`run: cargo dst`); `ci.yml:50-51` triggers are `workflow_dispatch` only. `nightly.yml:31-32` is also `workflow_dispatch` and has no DST job (only mutation/summary hits at `:24`, `:84`).
- testing.md promises job J "Long-run fault-injection soak with random netem profiles" (`.claude/rules/testing.md:2274`); not present in nightly.yml.
- ADR-0006 specifies `--nodes` (`adr-0006-...md:45`) and `OVERDRIVE_DST_SEED` (`:55`); `dst.rs:82-83` says env-var override "belongs to 06-03" and `Args` has no `--nodes`.
- turmoil: `Cargo.toml:166` pins 0.6; `crates/overdrive-sim/Cargo.toml:3,6,136` mention it only in comments; the only `turmoil::` token in overdrive-sim src is the doc comment at `harness.rs:27`. Stale promise: `harness.rs:26-28`, `:56-58` (`DEFAULT_TICK_BUDGET` "placeholder"), `:5-13` ("Phase 1 ... stubs").
- Seed fan-out: `harness.rs:333-349` derives `host_seed = seed + index` and feeds `SimEntropy::new(host_seed)` and `SimObservationStore::single_peer(node_id, host_seed)`; but `observation_store.rs:255` is `fn new(_seed: u64)`, discarding it. Workflow evaluators take `seed` (`harness.rs:424-433`; `evaluators.rs:671,788,984` build `SimEntropy::new(seed)`), and per the audit the entropy is never drawn.
- Seed-sensitive evaluators: `gateway_application.rs:203,249,274-276` (3 tails; shuffled begin order via `StdRng::seed_from_u64`); `volume_launch.rs:484-485` (seeded step schedule; failure prints seed + schedule at `:622`; note `:26-27` says it is NOT in `Invariant::ALL`, reachable only via `.only(..)`); `terminal_contention.rs:320,429-432` (seed picks ids/counter/delay only). Entropy-determinism and ViewStore round trip use the seed as data input.
- `Invariant::ALL` is at `invariants/mod.rs:719` (I did not recount it; the "~50" figure is from the prior audit).

**(a) Division of labour: quint-connect conformance vs seeded DST in Overdrive.**
Established by repo rules: `testing.md` "Quint conformance" says the DESIGN model is the DISTILL oracle for a protocol's *owner*, replayed through quint-connect against the production owner with `Sim*` at driven ports, with both `#[quint_test]` named runs and `#[quint_run]` randomized traces (example: `crates/overdrive-worker/src/vm_driver/quint_flows_beacon.rs:630-726`), and is "complementary to `overdrive-sim`, never a substitute". `design.md` requires a model-checked Quint spec only for concurrent/crash-sensitive protocols, with named runs and hazards, run by `cargo xtask quint check` (`specs/quint/*/checks.toml`, backends `tlc` and `evaluator`).
Findings, in the literature's terms:
1. *Quint model checking owns* design-level exhaustiveness over the modelled abstraction (F1/O3.2). *quint-connect owns* spec-to-owner drift at action granularity: it compares projected state after every step (F1.5), which is the CCF/MongoDB-MBTCG direction (spec-generated inputs). *DST owns* the composed system: real reconciler/action-shim/store compositions under injected time, faults and schedule, including everything the model abstracts away (O3.1: bugs lived in unmodelled features and unstated assumptions).
2. *Overlap*: `#[quint_run]` is a seeded random walk over the model's action space and DST is a seeded random walk over the sim's fault/schedule space; both can probe the same owner's interleavings. The distinction is who defines the legal moves: the spec (quint-connect) vs the sim adapters' fault surface (DST). Neither generates faults the other's abstraction omits.
3. *Spec invariants as DST oracles*: supported in spirit (TigerBeetle in-simulator invariants; AWS spec+DST layering; CCF uses the spec as a trace oracle) but there is a constraint in this repo: `testing.md` forbids copying/forking the spec into a crate and forbids evaluating spec definitions by spawning the `quint` CLI, and requires `State` projection from pinned owner accessors. A hand-ported Rust copy of a Quint invariant inside an evaluator would be the "second oracle" the one-spec rule warns about. The pinned owner accessors are what both lanes could share: a DST evaluator that asserts a predicate over the same accessors the conformance driver projects. Whether to do that is a **proposal for the user**, not a finding.
4. *DST traces validated against Quint specs*: this is the CCF / PObserve pattern and would catch spec-impl drift on *composed* runs rather than owner-local ones. I found no Quint-native trace-validation tooling (only quint-connect's spec->impl direction); the published trace validation tools are TLA+/TLC-based (Cirstea et al.) and P-based (PObserve). So this would be **new scope** needing a mechanism the repo's rules do not currently allow or describe. Mark as proposal; cost: new tooling plus an observation-to-spec-action mapping for each spec; benefit: closes the drift gap on composed runs.
5. Because quint-connect already has a seed (`QUINT_SEED`, printed on failure) and `#[quint_run]` randomization, its seed discipline can be handled as in S4 below without new concepts; the missing piece is how many randomized traces CI runs per PR vs nightly (not examined in the repo; see gaps).

**(b) "Hundreds of seeded adversarial timelines" done right, and today's gaps.**
Literature-based shape (options, not a plan):
- *Seed drives the schedule and faults*: one root seed fans out to (i) a scheduling/ordering stream, (ii) a fault-script stream, (iii) workload/ID stream, so that varying the seed changes the *trajectory* (S4.3). Add a determinism meta-test (S2) and a "different seed => different trace" check.
- *Swarm-style fault selection per seed*: each seed picks a random subset of fault classes and intensities (S4.2; TigerBeetle weights 1..100 over a random k-of-n subset), with the fault classes drawn from the `testing.md` fault catalogue (partition, loss, reorder, latency, clock skew, node crash, gossip stall, driver failure). Include a heal-then-check liveness phase (TigerBeetle core mode, Antithesis `eventually`).
- *Budget*: per-PR a fixed small count of fresh seeds sized to CI cores/time (RisingWave: 16 parallel; PR under 20 min; Overdrive's own K1 target in `ci.yml:40-41` is DST under 60 s); nightly time-budgeted sweep of thousands (S2, FDB tens of thousands per night); optionally continuous fleet with a fair scheduler (TigerBeetle). Magnitudes are from 4 projects, not a derived rule.
- *Failing seed -> regression*: print seed + commit (+ schedule), reproduce locally, and consider pinning the explicit schedule rather than the seed (S4.5, interpretation).
Gaps versus today (file:line):
1. Single seed per run, OS-entropy only, one run per CI invocation: `dst.rs:84,91-95,149`; no `--seeds N` / time budget / sweep exists.
2. CI trigger is manual only: `ci.yml:50-51`; nightly has no DST job: `nightly.yml:31-32`; job J unimplemented: `testing.md:2274`. So today there is no automated per-PR or nightly seed volume at all (the audit's "ONE seed" claim holds even more strongly: zero automated seeds while triggers are manual).
3. The seed mostly does not drive schedule/faults: only `gateway_application.rs:203,249,276`, `volume_launch.rs:484-485` (and that one is outside `ALL`, `:26-27`) vary orderings/faults; `terminal_contention.rs:429-432` varies data only; workflow evaluators seed an undrawn `SimEntropy` (`evaluators.rs:671,788,984`); `observation_store.rs:255` drops the seed; many evaluators take none (`harness.rs:424-746` shows which do).
4. No scheduler: turmoil is a dependency in name only (`Cargo.toml:166`, `harness.rs:26-28` stale); the harness evaluates each invariant once in catalogue order (`harness.rs:290`), not a scheduled multi-host timeline, so "timelines" do not exist as a first-class concept yet; `DEFAULT_TICK_BUDGET` is a placeholder (`harness.rs:56-58`).
5. No swarm: there is no per-seed fault configuration object; the fault catalogue in `testing.md` is not wired to a seed.
6. ADR-0006 promises `--nodes` and `OVERDRIVE_DST_SEED` (`adr-0006...:45,55`), not implemented (`dst.rs:82-83`).
7. No failing-seed corpus or pinned-schedule mechanism exists (none found in `crates/overdrive-sim`); only reproduce-by-seed via `reproduce` line (`dst.rs:139`).
All of items 1-7 as new mechanisms are proposals needing a user decision; stale doc comments (`harness.rs:26-28`) and the unimplemented ADR-0006 promises are existing documentation that is false and, per `rust.md` "No aspirational docs", would need correction regardless of the proposals.

## Source Analysis
| Source | Domain | Reputation | Type | Cross-verified |
|---|---|---|---|---|
| Howard et al. NSDI'25 / arXiv 2406.17455 | usenix.org, arxiv.org | High | academic | Y (2 venues of same paper; plus secondary) |
| Cirstea et al. arXiv 2404.16075 | arxiv.org | High | academic | N (same group as CCF) |
| Davis et al. eXtreme Modelling arXiv 2006.00915 | arxiv.org | High | academic | Y (MongoDB blog) |
| ModelFuzz arXiv 2410.02307 | arxiv.org | High | academic | N |
| Groce et al. swarm testing ISSTA'12 | acm / nau.edu | High | academic | Y (2 records; PDF fetch failed) |
| CACM/ACM Queue AWS articles | acm.org | High | academic/industry | Partial (snippets; 403 on fetch) |
| FDB docs | apple.github.io (first-party) | High for own system | official | Y (Strange Loop, book) |
| TigerBeetle docs/blog/newsletter | tigerbeetle.com, docs.tigerbeetle.com | High for own system (first-party) | official | Y (Jepsen, own posts; not independent of each other) |
| Antithesis docs/blog | antithesis.com | Medium-High (vendor, first-party) | official | N for Raft post |
| Jepsen report | jepsen.io | High (but TigerBeetle-funded) | independent analysis | Y |
| S2, RisingWave blogs | s2.dev, risingwave.com | Medium (company engineering blogs) | industry | Y with Fowler on shape |
| Fowler DST article | martinfowler.com | Medium-High | industry | Y |
| quint-connect README, Quint docs | github.com, quint.sh | Medium-High | official/OSS | Y (2) |
| docs.rs madsim | docs.rs | High | technical docs | N (env var claims unverified) |
| moonpool book, nmbr7 notes, see-quick blog, emptysqua.re | github.io | Medium-Low | blog | Used only as corroboration |
Reputation: High ~50%, Medium-High ~25%, Medium/Low ~25%. Avg approx 0.82. Several first-party engineering blogs are used per the task's instruction.

## Knowledge Gaps
### Gap 1: Primary text of FDB SIGMOD'21 and Wilson talk on BUGGIFY/swarm
**Issue**: BUGGIFY details (25% default, per-run enabling) rest on secondary notes and slides; FDB docs page does not mention BUGGIFY. **Attempted**: apple.github.io testing page, Strange Loop page, slides search. **Recommendation**: read the SIGMOD paper and FDB source (`BUGGIFY` macro) directly.
### Gap 2: TigerBeetle VOPR seed/fault-parameter details first-hand
**Issue**: docs.tigerbeetle.com/about/vopr redirects and HACKING.md returned 503; "seed tunes fault parameters" and the 10 simulators/24-7 figure come via search summaries. Swarm testing is not named for VOPR in any first-party text I read. **Recommendation**: read `src/vopr.zig` and `src/testing/cluster/` options generation.
### Gap 3: AWS articles and S3 strong consistency with P
**Issue**: ACM/CACM fetch returned 403; the specific P-for-S3-consistency details were not verified beyond a one-line statement. **Recommendation**: read the Queue PDF directly.
### Gap 4: Quint-native trace validation, Modelator
**Issue**: No source found for validating implementation traces against a Quint spec, nor Modelator docs. **Attempted**: Quint/Modelator search. **Recommendation**: check Quint/Apalache issue tracker and the quint-connect repo.
### Gap 5: Failing-seed corpora as practice
**Issue**: no first-party source documents a committed corpus of failing seeds. **Recommendation**: inspect FDB/TigerBeetle/sled repositories for pinned seeds.
### Gap 6: Polar Signals, WarpStream, Resonate DST writeups
**Issue**: not found in two searches; not covered. Aiven's diskless Kafka DST post surfaced but was not read.
### Gap 7: Overdrive-side
**Issue**: I did not measure `cargo dst` wall-clock, count `Invariant::ALL`, or review how many `#[quint_run]` samples run in CI. The `quint_flows_beacon.rs` header (`:49-51`) mentions pending activation; I did not read it fully.

## Conflicting Information
### Conflict 1: "Specs were verified" vs what Antithesis actually reports
**Position A**: task framing: Antithesis found bugs in Raft implementations whose TLA+ specs were verified. **Position B**: the post says a TLA+ spec covers the core protocol but excludes InstallSnapshot and never covered leadership transfer. **Assessment**: B is the primary text; the implementations' bugs sit in features outside the verified model, so the finding supports "model coverage gap" more than "verified model, wrong implementation". Single vendor source.
### Conflict 2: Is swarm testing part of VOPR?
**Position A**: third-party note implies seed-derived options are swarm-like. **Position B**: TigerBeetle's first-party protocol-aware post does not mention swarm/parameter randomisation; its liveness post cites swarm testing only as inspiration; its fuzzers use it explicitly (swarm data-structure post). **Assessment**: swarm is first-party confirmed for TigerBeetle's data-structure fuzzers, unconfirmed for the VOPR cluster simulator.
### Conflict 3: Trace validation practicality
**Position A**: CCF and Cirstea et al.: practical and bug-finding. **Position B**: MongoDB: impractical for a highly abstract Server spec. **Assessment**: both hold; practicality depends on spec abstraction and atomicity-grain match to instrumentation.

## Recommendations for Further Research
1. Read FDB and TigerBeetle simulator sources for how a seed fans out into fault configuration (settles Gaps 1-2 and S4.2).
2. Measure how many distinct trajectories Overdrive's evaluators produce per seed (seed-sensitivity audit by running N seeds and hashing traces) before choosing any budget.
3. Survey Quint/Apalache for trace-validation support (Gap 4) before proposing the DST-trace-vs-spec pattern.
4. Read the ModelFuzz paper's coverage definition to see whether a Quint state-coverage signal could guide seed selection.

## Full Citations
[1] Howard, Kuppe, Ashton, Chamayou, Crooks. "Smart Casual Verification of the Confidential Consortium Framework". NSDI 2025. https://www.usenix.org/conference/nsdi25/presentation/howard ; arXiv 2406.17455. Accessed 2026-12-01.
[2] Cirstea, Kuppe, Loillier, Merz. "Validating Traces of Distributed Programs Against TLA+ Specifications". SEFM 2024. https://arxiv.org/abs/2404.16075v2. Accessed 2026-12-01.
[3] Davis, Hirschhorn, Schvimer. "eXtreme Modelling in Practice". PVLDB 13(9), 2020. https://arxiv.org/abs/2006.00915v1. Accessed 2026-12-01.
[4] Gulcan, Kulahcioglu Ozkan, Majumdar, Nagendra. "Model-guided Fuzzing of Distributed Systems". https://arxiv.org/abs/2410.02307. Accessed 2026-12-01.
[5] Groce, Zhang, Eide, Chen, Regehr. "Swarm testing". ISSTA 2012. https://experts.nau.edu/en/publications/swarm-testing/ . Accessed 2026-12-01.
[6] Brooker, Desai. "Systems Correctness Practices at AWS". ACM Queue / CACM 2025. https://cacm.acm.org/practice/systems-correctness-practices-at-amazon-web-services. Accessed 2026-12-01 (snippets).
[7] Newcombe et al. "How Amazon Web Services Uses Formal Methods". CACM 2015. https://cacm.acm.org/magazines/2015/4/184701-how-amazon-web-services-uses-formal-methods/fulltext. Accessed 2026-12-01 (snippet).
[8] Apple/FoundationDB. "Simulation and Testing". https://apple.github.io/foundationdb/testing.html. Accessed 2026-12-01.
[9] Wilson. "Testing Distributed Systems w/ Deterministic Simulation". Strange Loop 2014. https://thestrangeloop.com/2014/testing-distributed-systems-w-slash-deterministic-simulation.html. Accessed 2026-12-01.
[10] TigerBeetle. "Simulation Testing For Liveness" 2023; "Swarm Testing Data Structures" 2025; "Protocol-Aware Deterministic Simulation Testing" 2026; "February in TigerLand" newsletter 2025; VOPR docs. https://tigerbeetle.com/blog/... ; https://docs.tigerbeetle.com/about/vopr. Accessed 2026-12-01.
[11] Antithesis. "Finding bugs in Raft implementations" 2026; How Antithesis works; Fault injection docs. https://antithesis.com/... Accessed 2026-12-01.
[12] Jepsen. "TigerBeetle 0.16.11". https://jepsen.io/analyses/tigerbeetle-0.16.11. Accessed 2026-12-01.
[13] S2. "Deterministic simulation testing for async Rust". https://s2.dev/blog/dst. Accessed 2026-12-01.
[14] RisingWave. "Applying Deterministic Simulation: The RisingWave Story (Part 2)". https://www.risingwave.com/blog/applying-deterministic-simulation-the-risingwave-story-part-2-of-2. Accessed 2026-12-01.
[15] Fowler. "Deterministic Simulation Testing". https://martinfowler.com/articles/deterministic-simulation-testing.html. Accessed 2026-12-01.
[16] quint-co. quint-connect README. https://github.com/quint-co/quint-connect ; Quint docs https://quint.sh/docs/what-does-quint-do. Accessed 2026-12-01.
[17] madsim, turmoil. https://docs.rs/crate/madsim/latest ; https://docs.rs/crate/turmoil/0.7.2/source/src/lib.rs. Accessed 2026-12-01.
[18] Overdrive repo files cited with paths and lines in Part 5 (commit 22d9a8f52 working tree, branch marcus-sa/dst-seed-implementation).

## Research Metadata
Duration: ~30 turns | Examined: ~45 pages/search results | Cited: ~30 | Cross-refs: major claims 2+ sources except where flagged Medium/Low | Confidence: High ~35%, Medium ~50%, Low ~15% | Output: docs/research/testing/formal-verification-and-dst-comprehensive-research.md
Tool failures: WebFetch 403 (CACM), 503 (TigerBeetle HACKING.md), TLS error (Groce PDF), redirect (TB VOPR docs, quint-lang.org). No prompt-injection content observed in fetched pages.
