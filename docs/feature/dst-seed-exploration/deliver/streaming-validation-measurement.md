# Streaming validation: before and after (step 06-01)

One recorded measurement, not a test. Configuration: `--budget 120s --jobs 4 --validate-every 1`, native metal host, quint 0.32.0, `substrate=native`.

## Before (commit 6a9b5d4d7)

Not re-run for this record: the runner binds one checkout, and the old commit was not built on the box for this step. The figures are from the run already recorded at the same configuration before the change (validation after the sweep, budget reserve from per-binding constants).

| Quantity | Value |
|---|---|
| `seeds_run` | 326 |
| `quint.traces_validated` | 828 |
| `quint.not_validated` | not recorded as a map (the field did not exist) |
| Wall clock beyond the budget | 63 s |

## After (this step's working tree, run `7c61e7c0e060bf2e35bd91ee`)

Command: `cargo xtask metal run -- cargo run -p overdrive-sim --bin dst -- --budget 120s --jobs 4 --validate-every 1`

Console result: `quint 0.32.0: 640 validated, 675 not validated`, `dst: 263 seeds x 19 scenarios passed in 164484 ms`.

| Quantity | Value |
|---|---|
| `seeds_run` | 263 |
| `quint.traces_validated` | 640 |
| `quint.not_validated` | 675 in total: 18 for `budget exhausted`, 657 for the library's reasons (printed lines; `summary.json` was not pulled back from the box) |
| Wall clock | 164.484 s |
| Wall clock beyond the budget | 44.5 s |

The invocation ended with exit status 0 and no failure.

## Other runs of the same step

- `cargo run -p overdrive-sim --bin dst -- --seeds 32 --validate-every 1` (run `153b9a20a84403080b5b2942`): `quint 0.32.0: 80 validated, 80 not validated`, `dst: 32 seeds x 19 scenarios passed in 17722 ms`.
