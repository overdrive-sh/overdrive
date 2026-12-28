# Trace validation during the sweep, under a 120 s budget: one run per arm

Historical record: the wall-clock budget this measured was deleted by Decision 21 (2026-12-28; step 06-02); the nightly sizes exploration by seed count.

A measurement, not a test. It records what two single runs printed. One run per arm gives no spread, so it
supports no claim of improvement and no claim that the overrun bound holds.

Command, both arms: `cargo run -p overdrive-sim --bin dst -- --budget 120s --jobs 4 --validate-every 1`, run as
`OVERDRIVE_METAL_LEASE_TIMEOUT_SECONDS=1700 cargo xtask metal run -- <command>`.

Substrate, both arms: `OVERDRIVE_METAL_SUBSTRATE substrate=native` (the metal box), quint 0.32.0.

Source of the figures: `cargo xtask metal pull` does not transfer `target/`, so `summary.json` was not
retrieved. `seeds_run`, validated, the not-validated reasons with their counts, and the wall clock are read from
the printed output: the closing `quint 0.32.0: N validated, M not validated` and `dst: N seeds x 19 scenarios
passed in T ms` lines, and the per-trace `quint: <scenario> <origin> not validated: <reason>` lines, counted by
reason.

| | Before | After |
|---|---|---|
| Commit | `6a9b5d4d7` (validation after the sweep), built in a clean worktree | `b55bff9e9` (validation while the sweep runs) |
| Metal run id | `75265013bd5a59fe0032c1c4` | `cef26e0057a98d17f970a4be` |
| Sweep root seed | 4245059416456187043 | 8538297402249501104 |
| `seeds_run` | 325 | 223 |
| Traces validated | 817 | 540 |
| Traces not validated | 808 | 575 |
| Not validated, `a schedule row the spec has no action for` | 808 | 554 |
| Not validated, `budget exhausted` | 0 | 21 |
| Wall clock | 211.368 s | 197.295 s |
| Wall clock beyond the 120 s budget | 91.4 s | 77.3 s |
| Exit status, failures | 0, none | 0, none |

Both arms ended with `dst: N seeds x 19 scenarios passed`.

Seeds run and traces validated are both lower in the after run than in the before run. The two runs draw
different seeds (different sweep root seeds), and the arms share one box with no control for other load, so this
record does not attribute the difference to the change.

An earlier after-arm run on the working tree before the review fixes (run `7c61e7c0e060bf2e35bd91ee`, recorded
in the previous version of this file) printed 263 seeds, 640 validated, 675 not validated (18 `budget
exhausted`) and a wall clock of 164.484 s, so the run-to-run spread of one arm is not small.

A shorter after-arm run, `--seeds 32 --validate-every 1` (run `09366a4d58d71d1c163aed44`), printed `79
validated, 81 not validated` and `32 seeds x 19 scenarios passed in 17319 ms`.
