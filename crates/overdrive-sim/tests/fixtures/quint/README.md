Recorded output of `quint test --main <module> --match '^trace_' <file>` (quint 0.33.1 except where a fixture names its own version, stdout and stderr merged), one file per verdict shape the `dst` binary's verdict mapper must classify. Exit status: all-pass 0; rejections 1; typecheck error 1.
Recorded once by the acceptance designer; no test runs `quint` (ADR-0402).
- `quint-test-all-pass.txt`: `trace_1`, `trace_2` pass.
- `quint-test-rejections.txt`: `trace_1` passes; `trace_2` fails `Expect condition does not hold true` (state mismatch); `trace_3` fails `Cannot continue to "expect"` (action not enabled).
- `quint-test-typecheck-error.txt`: `Error [QNT404]` before any run is reported.
- `quint-test-disabled-final-action.txt` (quint 0.32.0, the pinned minimum; recorded on the metal host): `trace_1` and `trace_3` pass; `trace_2` ends in a `then` whose action is not enabled with no `expect` after it, which Quint reports as `Error [QNT511]: Test trace_2 returned false` (not `QNT508`). Exit status 1.
