# Code review: streaming trace validation and the DST cadence (phase 06)

Change: `0da595109..62ed15126` on `main` (this feature's commits only). Five lenses (adversarial,
subtractive, bug hunter, security, performance), all `sonnet`, code mode, over the combined patch.
Before the round:
- the full `overdrive-sim` suite with `integration-tests` passed (metal run `ed7e4c5ccc76d977db21c882`:
  748 passed, 1 skipped);
- workspace clippy `-D warnings` with `integration-tests,kvm-tests` was clean (run
  `03ded1c486b38a25fe3e2545`);
- the `overdrive-sim` doctests passed (run `498d7eae5adf6174a3f937ef`).

Disposition key: **fix** (in scope, routed to the owner), **proposal** (adds scope; the user
decides), **declined** (with the reason), **note** (no action).

## Adversarial

| Id | Sev | Finding | Owner | Disposition |
|---|---|---|---|---|
| F1 | MAJOR | The measurement's "before" arm was not run at `6a9b5d4d7`; its figures have no retained source; the "after" arm names no commit; `summary.json` was not pulled | crafter | fix: run both arms on metal at `6a9b5d4d7` and at the step commit, pull both `summary.json`, record run ids and commits, and make no comparative claim beyond the observed values |
| F2 | MINOR | The record does not state that seeds and validated traces both fell; its heading carries a step id | crafter | fix (with F1) |
| F3 | MAJOR | Criterion 3's overrun bound (wall clock past the budget ≤ the longest in-flight unit) is asserted by no test | acceptance designer | fix: assert it with a stand-in of known chunk duration |
| F4 | MAJOR | The deadline test depends on real seeds and a 3 s budget queuing 20 gateway traces in time, and on the real corpus holding no entry for its scenario | acceptance designer | fix: make it deterministic |
| F5 | MAJOR | The panic half of the fault criterion has no test | — | note: no production path makes a chunk worker panic. `catch_unwind` guards against our own renderer or parser bug, whose only reachable effect would be aborting the whole invocation. That makes this a no-obligation ruling |
| F6 | MINOR | `conclude` labels any unjudged slot "budget exhausted", which would mislabel a mandatory trace or any trace in a run with no budget | crafter | fix: take the reason from what is left queued and fresh; any other unjudged slot is unreachable |
| F7 | MINOR | The full drain is not exercised through `--seed` or `--replay`; a full mandatory chunk after the deadline is not exercised | acceptance designer | fix: cover the two criteria |
| F8 | MINOR | A mid-file `use` and a one-line `jobs_arg` wrapper in `tests.rs` | acceptance designer | fix (with S-5) |
| F9 | MINOR | (a) the nightly `dst` job also runs on a manual dispatch meant for mutants, while the header says only mutants runs by hand; (b) the CI `dst` job uploads only `output.log` and `summary.json`, not the retained failure files its `cause` cites; (c) `install-quint.sh`'s "CONSUMED BY" names only the `quint` job | crafter | fix: gate `dst` to the schedule; upload `target/dst/`; correct the comment |
| F10 | MINOR | `rg turmoil` still matches ADR-0004 and ADR-0017 | architect | fix: confirm they are superseded history or correct them |
| F11 | — | The pending test bodies and their activation landed in one commit, so no baseline exists to diff the activation against | — | note: raised at `des-verify-integrity`. The adversarial read found no weakened assertion |

## Subtractive

| Id | Finding | Owner | Disposition |
|---|---|---|---|
| S-1 | `Quint::validate` (multi-trace chunker) has one caller, the shrink oracle, and it passes one trace | architect, crafter | fix: the shrink oracle calls `validate_chunk` and `validate` is deleted with its test. The architect corrects the delta sentence |
| S-2 | `run_chunk` falls back to a tool error when there are fewer verdicts than runs, which construction rules out | crafter | fix: pair runs and verdicts so a mismatch is unreachable |
| S-3 | Poison recovery on a `std` mutex with no panic source; a redundant `.max(1)` | crafter | fix: `parking_lot::Mutex` (`rust.md`); drop `.max(1)` |
| S-4 | `conclude` fills every slot and then matches `None` with `unreachable!` | crafter | fix (with F6) |
| S-5 | `EnvScope` duplicates `EnvGuard`; `jobs_arg` wraps `to_string` | acceptance designer | fix: one guard |
| S-6 | The nightly `bpf-build` job copies the CI one, including the `bpf-clippy` lint and BTF check the `dst` job does not need | crafter | fix: drop the lint steps from the nightly copy |
| S-7 | `--jobs "$(nproc)"` and `--validate-every 1` restate CLI defaults | — | declined: the contract pins both commands verbatim, and a change to a default must not silently change what the nightly runs |
| S-8 | Decision numbers in test doc comments and `nightly.yml`; a step id in the measurement heading | acceptance designer, crafter | fix: name the contract section or ADR |

## Bug hunter

| Id | Finding | Owner | Disposition |
|---|---|---|---|
| B-1 | Retained-failure file names and chunk membership depend on thread timing | — | declined: the pinned determinism contract names chunk tool errors, `trace_<k>` labels and retained file names as chunk-dependent. Verdicts per key are not chunk-dependent |
| B-H1 | `quint test` has no per-process timeout | — | proposal (adds a mechanism); see the user summary |
| B-H2 | The chunk module file leaks if a panic hits between write and remove | — | note: no panic source between the two (the bug hunter found none); same no-obligation reasoning as F5 |
| B-H3 | Tool-error dedup by detail text can merge two chunks' errors | — | note: the detail text names the chunk's run, not the seed; pre-existing dedup |
| B-H4 | The nightly timeout margin over the 2 h budget is unmeasured | — | note: 50 min covers the cold compile and one in-flight chunk; the first scheduled run shows it |

## Security

No findings. Checked clean: chunk paths and the per-process serial, the fixed `quint` argv, interpolation of static bindings only, no secrets in `target/dst/`, `permissions: contents: read`, triggers (schedule and dispatch, no `pull_request_target`), checksum-verified Quint install, bounded processes and chunk size. X-H1 is B-H1.

## Performance

| Id | Finding | Owner | Disposition |
|---|---|---|---|
| P-1 | A 20-run volume chunk holds about two `CpCrash`-then-`Reclaim` runs on average (9.5 % of the spike's pool), so a volume chunk is roughly 80–170 s, not 8.5 s; the delta's "one chunk, 37 to 87 s" example understates the overrun | architect | fix: correct the delta's overrun and cost wording; the measurement of slow runs per chunk is a proposal (see the user summary) |
| P-2 | The final drain runs at most one chunk per binding | — | declined: the leftover of each binding is under 20 runs by construction, so the tail is one chunk per binding, which is the contract's overrun |
| P-3 | The measurement is one run per arm with a reused before arm | crafter | fix: as F1. The record claims only what it observed; nine replicates are a benchmark, which the contract does not ask for |
| P-H1 | Nightly sizing on a hosted runner is unmeasured | — | note: as B-H4 |

## Review of the seed-count change (Decision 21)

Change: `f44181c7f..615af3dee`. Five lenses, all `sonnet`, code mode.
- The full `overdrive-sim` suite passed before the round (metal run `3865a0d3bb5731b28948b615`: 747 passed, 1 skipped).
- The bug hunter and security lenses filed no findings.

| Id | Lens | Finding | Owner | Disposition |
|---|---|---|---|---|
| A-1 | adversarial | No test proved that the sweep's corpus replay hands each entry's trace to validation. Every caller passed `Validation::off()`, and the real corpus is empty | acceptance designer | fixed: `a_sweep_hands_each_corpus_entry_s_trace_to_validation_for_one_verdict`. It fails (`left: 1, right: 5`, run `6b1402132dc3c114a570c9cc`) when the `offer_file` call is removed |
| A-2 | adversarial | The new tests landed in the crafter's commit, so their author cannot be verified from the diff | — | note: the acceptance designer authored them; the crafter committed them with the deletion |
| A-3 | adversarial | The held-chunk test's doc comment claims chunk sizes it never asserts | acceptance designer | fixed: the sizes are asserted |
| A-4 / S-1 / S-2 | adversarial, subtractive | Stale `Limit` and "nightly budget" text in the delta; deadline and "mandatory" vocabulary in test comments; distill rows naming the deleted CLI test | architect, acceptance designer | fixed |
| X-1 | security (note) | The claim that `output.log` shows where a hung `quint` stuck holds only for the seed phase, because verdict lines print after the drain | architect | fixed: the delta and Decision 21 state it accurately; no mechanism added |
| P-1 | performance | The contract gave no wall-time estimate for N = 5000 | architect | fixed: derived estimate of 54–83 min on 4 vCPU and 108–167 min on 2 vCPU. N is set from the first scheduled run |
| S-H1 | subtractive | `Arc<Shared>` where a scoped borrow could do | — | note: not deadline-caused; left to the refactor pass |
