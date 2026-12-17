Recorded output of `quint test --main <module> --match '^trace_' <file>` (quint 0.33.1, stdout and stderr merged), one file per verdict shape the `dst` binary's verdict mapper must classify. Exit status: all-pass 0; rejections 1; typecheck error 1.
Recorded once by the acceptance designer; no test runs `quint` (ADR-0402).
- `quint-test-all-pass.txt`: `trace_1`, `trace_2` pass.
- `quint-test-rejections.txt`: `trace_1` passes; `trace_2` fails `Expect condition does not hold true` (state mismatch); `trace_3` fails `Cannot continue to "expect"` (action not enabled).
- `quint-test-typecheck-error.txt`: `Error [QNT404]` before any run is reported.
