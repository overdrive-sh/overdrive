# Findings: a trace module imported from the spec, and the cost of fixed bounds

Probe: `spike-scratch/dst-trace-module-import/` (scripts `01-capture.sh` … `08-stats.py`,
scratch modules in `scratch/`, failed re-export variants in `variants/`, timings, captured chunks
and maxima in `evidence/`). All runs on the metal box with `quint 0.32.0`, kernel
`7.0.0-48-generic`; the import shapes in (b) were also checked locally on `quint 0.33.1` with the
same result.

## (a) Cost of fixed NA / FB bounds — WORKS

Traces were captured from real sweeps: `dst --seeds 300 --validate-every 1` over the volume and
gateway scenarios, with a recording `quint` shim first on `PATH` (dst deletes its chunks).
159 volume traces and 407 gateway traces were validated; about 87% of volume seeds yield no spec
trace and never reach `quint`.

Observed maxima (`evidence/observed-maxima.txt`):

| Quantity | Max observed | Coverage by cap |
|---|---|---|
| Largest allocation id in a volume trace | 4 | NA=3: 97.5%, NA=4: 100% |
| Fault actions in one volume trace | 6 | FB=4: 96.9%, FB=5: 99.4%, FB=6: 100% |
| Gateway stages in one trace | 3 | — |
| Gateway actions in one trace | 15 | — |

A trace above FB fails at its first fault action with `Cannot continue to "expect"`.

Time per chunk (10 runs):

| Chunk | Wall time | Effect of NA / FB |
|---|---|---|
| Volume, no `Reclaim` | 6.44 s dynamic; 6.45–6.58 s at NA 6/8/12 × FB 2/4/6 | none measurable |
| Gateway | about 2–3 s | none (no NA/FB) |
| Volume, with `CpCrash` then `Reclaim(a)` | 37–64 s | strongly NA-dependent |

Each `quint` invocation on the volume spec costs about 4.2 s fixed plus about 0.2 s per run. The
single `CpCrash` → `Reclaim` run costs 23.96 s at NA=4, 40.53 s at 6, 63.59 s at 8, 91.89 s at 10
and 125.50 s at 12. Only 3 of 159 volume traces contain it, and those three chunks account for
139 s of the 219 s volume sweep at NA=6. Whole sweep: 17 volume chunks took 234 s with the
dynamic import and 219 s in the new shape; 41 gateway chunks took 116 s and 83 s. `NA6-FB6`
passes every chunk; `FB=2` fails runs on four chunks and `FB=4` on two.

Recommendation: `NA = 6`, `FB = 6`. Above NA=6 only the `Reclaim` run slows. A trace above either
cap is not validated, never a rejection. The share of a sweep lost to over-cap traces is
unmeasured: no trace above the caps was captured.

## (b) Importing a trace module — DOESN'T WORK as `import vol_trace.*`; WORKS with wrappers

A module `vol_trace` that imports the real spec by relative path with fixed constants, defines
`action start_trace = init` and `def vol_projects(active, held) = st.active == active and
(st.claim != 0) == held and Safety`, and a chunk that does `import vol_trace.*`:

- The chunk sees only `vol_trace`'s own definitions. The spec's actions, `st` and `Safety` are
  `QNT404 Name … not found`. Quint imports are not transitive.
- `export node_volume.*` exposes the uninstantiated module: `QNT500 Uninitialized const NA`.
- `import … as nv` then `import nv.*` gives `QNT405 imports an unknown module nv`; `export nv.*`
  breaks typecheck or again exposes the uninstantiated module.
- Raw output of these attempts is printed by `06-import.sh` and not retained under `evidence/`;
  the codes above are as reported by the probe run. Other variants under `variants/` were tried by
  form; their outcomes are not recorded here.

The working form: `vol_trace` declares one wrapper per action it exposes, for example
`action t_WlStart(a: int): bool = WlStart(a)` (28 for the volume spec, one per `ConfStep` action);
the chunk uses `start_trace.then(t_WlStart(1))….expect(vol_projects(…))`. With wrappers:

- a passing trace passes;
- a wrong expect fails with `Error [QNT508]: Expect condition does not hold true`;
- an action that is not enabled fails with `Error [QNT508]: Cannot continue to "expect"` — both
  markers the verdict parser already recognises;
- `start_trace.expect(true)` passes and `start_trace.expect(false)` fails;
- `app_trace` on the gateway spec behaves the same, including `probe_result(tok, ok)`;
- all 58 captured chunks, converted to the wrapper shape, exit 0 with the same pass counts as the
  dynamic chunks.

Naming: a start action named `trace_start` is matched by `quint test --match '^trace_'` and runs
as an extra test. Use `start_trace`, and anchor the match as `^trace_[0-9]+$`.

## Not exercised

- The trace modules placed in the spec file beside `vol_conf` (the spike used separate files that
  import the spec). Step 05-03's typecheck confirms it.
- An instance argument naming the module's own `pure val` (`NA = TRACE_NA`); the spike used
  literals. Step 05-03 confirms it.

## Design implications

Recorded as decision Q10 (`design/wave-decisions.md`) and ADR-0422: wrappers in the trace module,
checked by the compile-time macro against each `#[action]`; caps `NA = FB = 6`; `start_trace`
and the anchored run match.

## Gate

PIVOT the import shape to per-action wrappers; PROMOTE fixed caps NA = 6, FB = 6.
