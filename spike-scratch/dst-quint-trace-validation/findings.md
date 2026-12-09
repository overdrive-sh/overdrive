# Findings — validating a production-owner trace against its Quint spec, in place

**Question.** Can a trace produced by driving a production owner under a seeded schedule be
validated against its existing Quint spec, imported in place, with every authored artefact being
Quint (or generated from Rust) and no hand-written TLA+?

**Spec:** `specs/quint/shared-guest-owner/shared_guest.qnt`, imported from its real path, instance
`shared_guest(OFF = Set(), REC = true, ENV = false)` (the parameters of the spec's `guest_conf` main).
**Owner:** `OwnerCore` (`crates/overdrive-testing/src/placement/owner_core.rs`), the owner of the
`owner_core/conformance.rs` quint-connect driver. It was chosen because it is `pub`; the smaller specs'
owners sit behind crate-private fixtures a standalone spike crate cannot reach.

**Environment:** native metal, Linux 7.0.0-38, quint 0.32.0, Apalache 0.56.1, TLC 2.19 (bundled in
`apalache.jar`), Temurin JDK 21.0.12.1, repo HEAD `22d9a8f52`. `crates/` and `specs/` untouched.

## Verdicts

| Route | Verdict | Real traces | Negative controls | Per-trace cost |
|---|---|---|---|---|
| A — generated Quint `run` + `quint test` | **WORKS** | 100/100 accepted | both rejected at step 5 | ~1.4 s quiet, ~2.5 s busy (single) |
| B — generated Quint trace module → `quint compile --target tlaplus` → TLC | **WORKS** (caveats) | 100/100 accepted | both rejected at step 5 | ~7.4 s quiet, ~10 s busy |

TLC accepts the Quint-compiled TLA+ unmodified. No TLA+ was written by hand; the `.tla` is compiler
stdout and the only non-Quint artefact is a 5-line TLC `.cfg` generated from Rust.

**Recommendation:** Route A as the trace validator (no JVM/cfg, cheaper); Route B only as a TLC
cross-check.

## How traces were produced

`trace-gen/` (standalone crate, path dependency on `overdrive-testing`) drives `OwnerCore::handle` from
a seeded `StdRng` schedule and records, per step, the action, its params and the state read through
`OwnerCore::observe()` — the same projection the conformance driver uses (`guest`, `gen`, `inflight`,
`queue`, `owners = !stopped`). 100 seeds, 7–12 steps each (mean 9.1). Action counts: Attached 297,
BootFinished 191, ExecFinished 157, IdleElapsed 100, ClientGone 84, GuestLost 53, ExecBound 26.

Caveat: this is thin "DST". `OwnerCore` is a pure sync state machine with no `Sim*` adapter at its
port; the sim is only the seeded schedule. The schedule proposes only guard-enabled events and reads
owner state only through `observe()`.

## Generated artefacts

- **Route A:** one `run` per trace:
  `run trace_1 = init.expect(<obs> and Safety).then(Attached(3)).expect(<obs> and Safety)...`.
  `then` checks enabledness; each `expect` checks observed projection == spec state and `Safety`.
- **Route B:** a Quint module with the trace as constants (`TR` events, `OBS` states, `pc` counter),
  `tstep` firing the action named by `TR[pc]`, `ObsMatch`, `Inv = and{Safety, ObsMatch}`,
  `NotDone = pc != N`. `quint compile --target tlaplus --main M --init tinit --step tstep --invariant Inv M.qnt > M.tla`,
  cfg `INIT q_init / NEXT q_step / INVARIANT <mod>_shared_guest_Safety / INVARIANT ObsMatch / INVARIANT NotDone`.
  Verdict rule: `NotDone` violated = accepted (reached `pc = N` with every state legal); `ObsMatch`/`Safety`
  violated = rejected at that state; deadlock at `pc = k` = step `k+1` not enabled.

## Predicted vs actual

**Route A.** Predicted batch-10 in 2–6 s and batch-100 under 20 s.
```
[batch 10]  wall 3.11 s   10 passing (948ms)    (host quiet)
singles seed 1..10: 1.37-1.43 s each            (quiet)   /  2.41-2.51 s each (busy)
[batch 100] wall 81.4 s   100 passing (71613ms) (busy)    /  91.9 s and 102.6 s on re-runs
```
Batch-10 held; **batch-100 falsified**. Typecheck of the 100-run module is ~18 s; evaluation is
superlinear in runs per module (0.14 s/trace at N=10, 0.23 at N=25, ~0.72 at N=100). Chunking to ≤10
runs per invocation is untested. Host was shared (loadavg ~17 on 16 cores) during N=100 and scaling
runs; treat timings as ±2x.

**Route B.** Predicted ~7 s per trace.
```
B seed=1  wall=7.40s compile_rc=0 tlc_rc=12 :: ACCEPT (pc=10 = N=10, ObsMatch+Safety held on every state)
10 traces (quiet): 7.29-7.49 s each, 73.6 s total
100 traces (busy): 10.0-10.3 s each, all ACCEPT, 1019.7 s total
tlc.log: "Error: Invariant NotDone is violated ... pc = 10 ... 11 states generated ... Finished in 00s"
```
Held. Cost is ~6.5 s `quint compile` (JVM + Apalache server + SANY) and ~1 s TLC. Predicted compile
under 3 s with a shared `--server-endpoint`: **falsified** (4.2–4.5 s).

Route B gotchas: `--out F` writes the JSON IR, not TLA+ (TLA+ is on stdout; TLC on the `--out` file fails
with "Module-Table lookup failure"); `quint verify --backend tlc` ANDs invariants into one `q_inv` and
always passes `-deadlock`, so no per-invariant diagnosis; with `quint verify` the file path must precede
`--invariants`; compiled invariant names are module-prefixed, so the cfg is per module.

## Negative controls

Both mutate step 5 of seed 1's trace (which both routes accept unmutated). Evidence: `out/neg-summary.txt`.

| Control | Route A | Route B |
|---|---|---|
| (i) step 5 relabelled to a spec-illegal action (`ExecBound` with no exec in flight) | `prefix_01..04` pass, `prefix_05` first failure (`QNT508 Cannot continue to "expect"`), 4.9 s | TLC deadlock at `pc=4` (step 5 not enabled), 10.2 s |
| (ii) projected state at step 5 has `owners=2`, violating `I_OWNER_UNIQUE` | `prefix_05` first failure (`QNT508 Expect condition does not hold true`), 5.0 s | `ObsMatch` violated after step 5 (`pc=5`), 10.2 s |

- `quint test` does not name the failing step (it highlights the whole `then` chain); the step is named
  only because the generator emits one run per prefix. Route B names it natively.
- Control (ii) is caught by observed-state equality, not by the spec invariant: the spec's invariants
  evaluate the spec's own state, which stays legal. An invariants-only variant (no equality) passed the
  mutated trace. `Safety` firing was not demonstrated in this spike.

## Translation and limits

- No translation failure on the spec. Generator-side mistakes only (import depth, TLA+ taken from `--out`,
  argument order).
- Instance parameters are restated: `import guest_conf.* from ...` fails `QNT404 Name 'init' not found`
  (imports are not transitive), so generated modules restate `shared_guest(OFF, REC, ENV)` — a drift risk
  if `guest_conf` changes.
- Spec runs leak into scope in generated modules (some fail under `ENV=false`); `--match '^trace_'` must
  be anchored.

## Effort to generalise

Roughly 1–2 days per spec once the owner is reachable: a recorder at the owner's driving ports (reuse the
driver's `switch!` table and `State::from_driver`) plus per-spec emitter data (action dispatch list,
projection list, instance parameters), derivable from the spec's `ConfStep` variant and the driver's
`State` fields.

Unsolved:
- **No-op events.** `OwnerCore::handle` ignores non-enabled events; a log of every delivered event contains
  steps the spec has no action for. Either the owner logs only accepted events, or the validator maps
  "ignored" to a spec stutter.
- **Environment actions** (`Arrive`, `ElectBegin`, `OwnerStarted`, `OwnerCrash`, the `ENV=true` actions)
  are not produced by the owner, so an owner trace cannot replay them.
- **Unreachable fixtures.** Most owners sit behind crate-private fixtures; tracing needs an in-crate
  recorder or a public recording seam.
- **Model-only variables** (ghosts, `conf_step`) are unconstrained by the observation; only projected
  variables are validated.

## Proposals (not done)

- Chunk Route A batches to ≤10 runs and re-measure.
- Run a hazard spec (`specs/quint/shared-guest-owner/hazard/`) to show `Safety` fires.
- Generate Route B's `tstep` dispatch from the `ConfStep` variant.

## Files

`trace-gen/` generator crate; `00`–`06` tool probes and first contact; `10-run.sh <N> <A|B|AB|Abatch|neg> [singles]`
measured runs (100-trace run: `10-run.sh 100 AB 10`); `11` side probes, `12` Route A scaling, `13` negative
controls. Evidence retained in `out/neg-summary.txt`, `out/gen10/`, `out/gen100/`.
Run via `cargo xtask metal run -- bash spike-scratch/dst-quint-trace-validation/<script>`.

Metal-box leftovers to clean: `target/spike-dst-quint`, `spike-scratch/dst-quint-trace-validation/out`,
`_apalache-out/` in the box checkout.

## Gate recommendation

Feasibility: WORKS for both routes on one spec with a pure owner. Not yet shown: a composed DST run with
`Sim*` adapters, environment actions, or invariant (not equality) detection.
